from PIL import Image, ImageDraw, ImageFilter


SURFACE_STYLES = {
    'cristal': ((30, 39, 54), (17, 24, 37), (14, 20, 31), (9, 14, 23), 18),
    'minimal': ((43, 48, 56), None, (23, 27, 33), None, 10),
    'oled': ((0, 0, 0), None, (7, 7, 9), None, 16),
    'neon': ((44, 15, 65), (12, 28, 48), (22, 8, 37), (7, 17, 31), 18),
    'acrilico': ((29, 66, 94), (15, 38, 63), (13, 34, 55), (8, 22, 40), 18),
    'editorial': ((61, 46, 32), (40, 30, 23), (30, 24, 19), None, 10),
    'grafito': ((73, 71, 72), (46, 45, 48), (34, 33, 37), (24, 24, 28), 14),
    'aurora': ((52, 35, 80), (15, 65, 74), (24, 19, 43), (8, 35, 43), 20),
    'liquid_glass': ((75, 91, 112), (31, 45, 65), (34, 49, 69), (13, 22, 36), 24),
}


def surface_style(name):
    return SURFACE_STYLES.get({'moderno':'cristal', 'clasico':'editorial'}.get(name, name), SURFACE_STYLES['cristal'])


def paint_surface(image, box, radius, style, alpha, color=None, panel=False):
    palette = surface_style(style)
    top, bottom = palette[2:4] if panel else palette[:2]
    if color is not None:
        if style == 'liquid_glass':
            top, bottom = tuple(round(value*.88+255*.12) for value in color), tuple(round(value*.72) for value in color)
        else:
            top, bottom = color, None
    if bottom is None:
        ImageDraw.Draw(image).rounded_rectangle(box, radius=radius, fill=(*top, alpha))
    else:
        layer = Image.new('RGBA', image.size)
        draw = ImageDraw.Draw(layer)
        for y in range(image.height):
            progress = y/max(1, image.height-1)
            rgb = tuple(round(a+(b-a)*progress) for a,b in zip(top,bottom))
            draw.line((0,y,image.width-1,y), fill=(*rgb,255))
        mask = Image.new('L', image.size)
        ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius, fill=alpha)
        layer.putalpha(mask)
        image.paste(layer,(0,0),mask.point(lambda value: 255 if value else 0))
    if style == 'liquid_glass':
        original_alpha = image.getchannel('A')
        width, height = image.size
        gloss = Image.new('RGBA', (max(1, width//4), max(1, height//4)))
        draw = ImageDraw.Draw(gloss)
        x1,y1,x2,y2 = (value/4 for value in box)
        span_x, span_y = x2-x1, y2-y1
        draw.ellipse((x1-span_x*.4, y1-span_y*.65, x1+span_x*.9, y1+span_y*.45),
                     fill=(222, 237, 255, round(alpha*.12)))
        draw.ellipse((x1+span_x*.55, y1+span_y*.65, x2+span_x*.3, y2+span_y*.25),
                     fill=(168, 213, 255, round(alpha*.07)))
        gloss = gloss.filter(ImageFilter.GaussianBlur(max(2, min(18, min(gloss.size)*.12))))
        gloss = gloss.resize(image.size, Image.Resampling.BILINEAR)
        image.alpha_composite(gloss)
        image.putalpha(original_alpha)
    if not panel and style in ('neon', 'aurora', 'editorial'):
        rgb = {'neon':(167,139,250), 'aurora':(45,212,191), 'editorial':(212,175,95)}[style]
        x1,y1,x2,y2 = box
        if y2-y1 > 2*radius+16:
            ImageDraw.Draw(image).rounded_rectangle((x1+6,y1+radius,x1+8,y2-radius), radius=1, fill=(*rgb,alpha))
