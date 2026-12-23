# Kaynak çizimler: kankord.svg -> son-tam.png, kankord-bas.svg -> son-bas.png (2048 px, arkası şeffaf)
from PIL import Image, ImageFilter
import struct, io, shutil, os
S=os.path.dirname(os.path.abspath(__file__)); R=os.path.normpath(os.path.join(S,'..','..'))+'/'
def sq(f,pad):
    m=Image.open(f'{S}/{f}').convert('RGBA'); m=m.crop(m.getchannel('A').point(lambda a:255 if a>8 else 0).getbbox()); w=round(max(m.size)*(1+2*pad)); q=Image.new('RGBA',(w,w)); q.paste(m,((w-m.size[0])//2,(w-m.size[1])//2)); return q
T,B=sq('son-tam.png',.02),sq('son-bas.png',.015)
def at(m,n):
    r=m.convert('RGBa').resize((n,n),Image.LANCZOS).convert('RGBA')
    if n<=48: a=r.getchannel('A'); r=r.filter(ImageFilter.UnsharpMask(.6,70,0)); r.putalpha(a)
    return r
at(B,512).save(R+'web/assets/icon.png',optimize=True); at(T,1024).save(R+'web/assets/logo.png',optimize=True); at(T,512).save(R+'crates/app/icons/icon.png',optimize=True); at(T,128).save(R+'crates/app/icons/128x128.png',optimize=True); at(B,32).save(R+'crates/app/icons/32x32.png',optimize=True)
sizes=[16,20,24,32,40,48,64,128,256]; blobs=[]
for n in sizes: b=io.BytesIO(); at(B if n<=48 else T,n).save(b,'PNG'); blobs.append(b.getvalue())
off=6+16*len(sizes); h=struct.pack('<HHH',0,1,len(sizes))
for n,b in zip(sizes,blobs): h+=struct.pack('<BBBBHHII',n%256,n%256,0,0,1,32,len(b),off); off+=len(b)
open(R+'crates/app/icons/icon.ico','wb').write(h+b''.join(blobs)); print(Image.open(R+'crates/app/icons/icon.ico').info['sizes'])
