"""Regenerate LanSprig's multi-resolution artwork (development only; Pillow)."""
from pathlib import Path
from PIL import Image, ImageDraw
import struct, io
root = Path(__file__).resolve().parent.parent
assets = root / "assets"
assets.mkdir(exist_ok=True)
sizes = [16,20,24,32,40,48,64,96,128,256]
def render(size):
    n = size * 4
    def q(v): return round(v*n/256)
    im = Image.new("RGBA", (n,n))
    mask = Image.new("L",(n,n))
    ImageDraw.Draw(mask).rounded_rectangle((q(12),q(12),q(244)-1,q(244)-1), radius=q(53), fill=255)
    gradient = Image.new("RGBA",(n,n))
    draw = ImageDraw.Draw(gradient)
    for y in range(n):
        t=y/(n-1)
        rgb=tuple(round(a+(b-a)*t) for a,b in zip((28,158,133),(10,98,84)))
        draw.line((0,y,n,y),fill=rgb+(255,))
    im.paste(gradient,(0,0),mask)
    d=ImageDraw.Draw(im)
    nodes=[(76,128),(177,70),(177,186)]
    for a,b in [(nodes[0],nodes[1]),(nodes[0],nodes[2])]:
        d.line(tuple(q(x) for x in (*a,*b)),fill=(246,255,250,255),width=max(1,q(20)))
    for x,y in nodes:
        r=25
        d.ellipse((q(x-r),q(y-r),q(x+r),q(y+r)),fill=(248,255,251,255))
    return im.resize((size,size),Image.Resampling.LANCZOS)
images={s:render(s) for s in sizes}
images[256].save(assets/"lansprig.png")
(assets/"tray.rgba").write_bytes(images[32].tobytes())
# Windows accepts PNG-compressed icon images (Vista and later).
buffers=[]
for s,im in images.items():
    b=io.BytesIO(); im.save(b,format="PNG",optimize=True); buffers.append(b.getvalue())
offset=6+16*len(sizes)
with (assets/"lansprig.ico").open("wb") as f:
    f.write(struct.pack("<HHH",0,1,len(sizes)))
    for s,b in zip(sizes,buffers):
        f.write(struct.pack("<BBBBHHII",s%256,s%256,0,0,1,32,len(b),offset))
        offset+=len(b)
    for b in buffers:f.write(b)
print("Generated icon sizes:",sizes)
