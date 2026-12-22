"""Draws the pictures of "All games" and "League only" (lanes with packets) as .html files next to this
script. Open each one in a browser at the size in its <svg> tag and save a screenshot as the .png:
all.html > all.png, all-banner.html > all-banner.png, lol.html > lol.png, lol-banner.html > lol-banner.png."""
from pathlib import Path
S = Path(__file__).parent

def cube(x,y,r,c,ink='#101316'):
    a=r*.866; P=lambda *q:' '.join(f'{u:.1f},{v:.1f}' for u,v in q); T,L,R=c
    t=(x,y-r);tr=(x+a,y-r/2);br=(x+a,y+r/2);b=(x,y+r);bl=(x-a,y+r/2);tl=(x-a,y-r/2);m=(x,y)
    return f'<g stroke="{ink}" stroke-width="{max(2,r*.055):.1f}" stroke-linejoin="round"><polygon points="{P(t,tr,m,tl)}" fill="{T}"/><polygon points="{P(tl,m,b,bl)}" fill="{L}"/><polygon points="{P(tr,br,b,m)}" fill="{R}"/></g>'
LIME=('#e2ff9f','#bbf64a','#7dba22'); GREY=('#59615f','#444b4a','#333939')
def lanes(w,h,on,r,lay,label_dark):
    # isometric lanes going up to the right; every lane carries cubes
    k=.57735; o=''
    for i,(c,cubes) in enumerate(lay):          # c: height of the lane at x=0
        lit=on is None or i in on; a,b=(-60,c+60*k),(w+60,c-(w+60)*k); t=r*.62
        o+=f'<polygon points="{a[0]},{a[1]-t} {b[0]},{b[1]-t} {b[0]},{b[1]+t} {a[0]},{a[1]+t}" fill="{"#2c3a1b" if lit else "#1f2326"}"/>'
        o+=f'<path d="M{a[0]} {a[1]+t}L{b[0]} {b[1]+t}" stroke="{"#5f8a22" if lit else "#2c3134"}" stroke-width="4"/><path d="M{a[0]} {a[1]}L{b[0]} {b[1]}" stroke="{"#bbf64a" if lit else "#454c4c"}" stroke-width="5" stroke-dasharray="2 22" stroke-linecap="round"/>'
    for i,(c,cubes) in enumerate(lay):
        lit=on is None or i in on
        for x in sorted(cubes,reverse=True): o+=f'<ellipse cx="{x}" cy="{c-x*k+r*.55}" rx="{r*.95}" ry="{r*.5}" fill="#0c0e10" opacity=".55"/>'+cube(x,c-x*k-r*.42,r,LIME if lit else GREY)
    fade=f'<rect width="{w}" height="{h}" fill="url(#f)"/>'
    g='<linearGradient id="f" x2="0" y2="1"><stop offset=".55" stop-color="#141719" stop-opacity="0"/><stop offset=".9" stop-color="#141719" stop-opacity=".96"/></linearGradient>' if label_dark=='bottom' else '<linearGradient id="f"><stop offset=".3" stop-color="#141719"/><stop offset=".72" stop-color="#141719" stop-opacity="0"/></linearGradient>'
    return f'<!doctype html><style>body{{margin:0}}svg{{display:block}}</style><svg width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs>{g}</defs><rect width="{w}" height="{h}" fill="#1a1e20"/>{o}{fade}</svg>'
tall=[(330,[150,470]),(520,[300,600]),(710,[90,430]),(900,[250,560]),(1090,[380,620])]
wide=[(250,[395]),(400,[330,540]),(550,[470,620])]
for n,on,on2 in (('all',None,None),('lol',{2},{1})):
    open(f'{S}/{n}.html','w').write(lanes(720,960,on,74,tall,'bottom')); open(f'{S}/{n}-banner.html','w').write(lanes(720,256,on2,44,wide,'left'))
