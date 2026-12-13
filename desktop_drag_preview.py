import win32con
import win32gui
from PIL import Image, ImageDraw

from window_utils import (get_hidden_owner_hwnd, release_layered_surface, resolve_styled_font,
                          update_layered_pil, update_layered_pos_alpha)


class DragPreview:
    ALPHA = 170

    def __init__(self, images, point, count=1):
        self.hwnd = 0
        self.point = None
        thumbnails = []
        for image in images[:3]:
            thumbnail = image.convert('RGBA')
            thumbnail.thumbnail((96, 96), Image.Resampling.LANCZOS)
            thumbnails.append(thumbnail)
        if not thumbnails:
            return
        side = max(max(image.size) for image in thumbnails)
        stack = 5*(len(thumbnails)-1)
        image = Image.new('RGBA', (side+stack+16, side+stack+16))
        for index in range(len(thumbnails)-1, -1, -1):
            thumbnail = thumbnails[index]
            image.alpha_composite(thumbnail, (8+(side-thumbnail.width)//2+index*5,
                                              8+(side-thumbnail.height)//2+index*5))
        if count > 1:
            draw = ImageDraw.Draw(image)
            font = resolve_styled_font('Segoe UI', 12, bold=True)
            text = str(count) if count < 1000 else '999+'
            width = max(22, round(draw.textlength(text, font=font))+12)
            draw.rounded_rectangle((image.width-width-2, 1, image.width-1, 23), radius=8,
                                   fill=(32, 97, 190, 255), outline=(189, 218, 255, 235))
            draw.text((image.width-width//2-2, 12), text, font=font, anchor='mm', fill='white')
        self.offset = (8+side//2, 8+side//2)
        x, y = point[0]-self.offset[0], point[1]-self.offset[1]
        try:
            self.hwnd = win32gui.CreateWindowEx(
                win32con.WS_EX_LAYERED | win32con.WS_EX_TRANSPARENT | win32con.WS_EX_NOACTIVATE | win32con.WS_EX_TOOLWINDOW,
                'Static', '', win32con.WS_POPUP, x, y, image.width, image.height,
                get_hidden_owner_hwnd('desktop_groups'), 0, 0, None,
            )
            if not update_layered_pil(self.hwnd, x, y, image, alpha=self.ALPHA):
                raise OSError('No se pudo mostrar la vista previa del arrastre.')
            win32gui.SetWindowPos(self.hwnd, win32con.HWND_TOPMOST, 0, 0, 0, 0,
                                  win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE | win32con.SWP_SHOWWINDOW)
            self.point = point
        except BaseException:
            self.close()
            raise

    def move(self, x, y):
        if self.hwnd and self.point != (x, y):
            x_win, y_win = x-self.offset[0], y-self.offset[1]
            if not update_layered_pos_alpha(self.hwnd, x_win, y_win, alpha=self.ALPHA):
                win32gui.SetWindowPos(self.hwnd, 0, x_win, y_win, 0, 0,
                                      win32con.SWP_NOSIZE | win32con.SWP_NOZORDER | win32con.SWP_NOACTIVATE)
            self.point = (x, y)

    def close(self):
        hwnd, self.hwnd = self.hwnd, 0
        if hwnd:
            release_layered_surface(hwnd)
            if win32gui.IsWindow(hwnd):
                win32gui.DestroyWindow(hwnd)
