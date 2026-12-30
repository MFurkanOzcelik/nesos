# Draws the README's moving pictures: python docs/media/make.py
# CSS keyframes only: GitHub shows an SVG inside <img>, where scripts do not run and no font can be
# loaded. The island's own texts stay Turkish in both languages, because the app's are.
import os
OUT = os.path.dirname(os.path.abspath(__file__))
# Private bytes, closed island, 15 s after the start (docs/ARCHITECTURE.md, "RAM bütçesi").
OLD_MB, NEW_MB = 175, 9
# A real song's name only: its cover and its words belong to others, so both are made up here.
SONG, ARTIST = "Island in the Sun", "Weezer"
FONT="'Segoe UI Variable Display','Segoe UI',system-ui,-apple-system,sans-serif"
OR="#f08a24"
def save(n,w,h,css,body,label):
    s=f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" role="img" aria-label="{label}" font-family="{FONT}">
<style>
text{{fill:#f6f6f8}} .s{{fill:#a5a5ae}} .b{{font-weight:600}}
{css}
@media (prefers-reduced-motion:reduce){{*{{animation:none!important}}.o,.n1{{opacity:0}}.k{{fill:{OR}}}.pl,.n2,.q0{{opacity:1}}}}
</style>
<clipPath id="page"><rect width="{w}" height="{h}" rx="28"/></clipPath><g clip-path="url(#page)">{body}</g>
</svg>'''
    open(os.path.join(OUT,n),"w",encoding="utf-8",newline="\n").write(s)

import math
def spring(w,z,secs,n=36):
    """The app's own springs (w rad/s, damping z) as a timing function over `secs`. The curve before
    it is for browsers without linear()."""
    def x(t):
        if z>=1: return 1-math.exp(-w*t)*(1+w*t)
        d=w*math.sqrt(1-z*z); return 1-math.exp(-z*w*t)*(math.cos(d*t)+z*w/d*math.sin(d*t))
    pts=",".join(f"{x(secs*i/n):.4f}".rstrip("0").rstrip(".") for i in range(n))
    return f"animation-timing-function:cubic-bezier(.3,1.1,.4,1);animation-timing-function:linear({pts},1)"
MORPH=.8
OPEN,CLOSE=spring(15,.78,MORPH),spring(19,1,MORPH)
EASE="animation-timing-function:cubic-bezier(.2,.7,.2,1)"
INOUT="animation-timing-function:cubic-bezier(.65,0,.35,1)"
def keys(name,dur,frames):
    """frames: (second, declarations); an entry's timing function runs to the next one."""
    return f"@keyframes {name}{{"+"".join(f"{t/dur*100:.3f}%{{{d}}}" for t,d in frames)+f"}}\n.{name}{{animation:{name} {dur}s infinite}}\n"
def island(states,dur,cx,top):
    """states: (second the change to it starts, w, h, r); the first is also where the loop ends."""
    g=lambda w,h,r:f"x:{cx-w/2}px;y:{top}px;width:{w}px;height:{h}px;rx:{r}px"
    k=[(0,g(*states[0][1:]))]; prev=states[0]
    for st in states[1:]:
        k+=[(st[0],g(*prev[1:])+";"+(OPEN if st[2]>prev[2] else CLOSE)),(st[0]+MORPH,g(*st[1:]))]; prev=st
    return keys("isl",dur,k+[(dur,g(*prev[1:]))])+f".isl{{{g(*states[0][1:])}}}\n"
def show(name,a,b,dur):
    """What the island holds from second a to b: it comes while the shell still grows, and is gone
    before the next shape is half way. The first one (a=0) is there again before the loop ends."""
    on,off="opacity:1;transform:none","opacity:0;transform:translateY(-5px) scale(.985)"
    new="opacity:0;transform:translateY(12px) scale(.965)"
    if a==0: return keys(name,dur,[(0,on),(b,on+";"+EASE),(b+.18,off),(b+.19,new),(dur-.72,new+";"+EASE),(dur-.2,on),(dur,on)])
    return keys(name,dur,[(0,new),(a+.08,new+";"+EASE),(a+.5,on),(b,on+";"+EASE),(b+.18,off),(b+.19,new),(dur,new)])+f".{name}{{opacity:0}}\n"
def roll(name,n,step,dur,at):
    """A list of n rows (the first ones repeated below) that moves up a row at a time and never
    has to run back."""
    k=[(0,"transform:none")]
    for i in range(n):
        t=at+i*dur/n; k+=[(t,f"transform:translateY({-i*step}px);{INOUT}"),(t+.5,f"transform:translateY({-(i+1)*step}px)")]
    return keys(name,dur,k+[(dur,f"transform:translateY({-n*step}px)")])

def eq(x,y,n=5,h=22,c=OR):
    return "".join(f'<rect class="eq" style="animation-duration:{(1.15,.92,1.31,1.03,1.22)[i%5]}s;animation-delay:-{(i*.37)%1.1:.2f}s;transform-origin:{x+i*7+2}px {y}px" x="{x+i*7}" y="{y-h/2}" width="4" height="{h}" rx="2" fill="{c}"/>' for i in range(n))
EQ="@keyframes eq{0%,100%{transform:scaleY(.3)}50%{transform:scaleY(1)}}\n.eq{animation:eq 1.1s ease-in-out infinite}\n"
COVER='<linearGradient id="cv" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ffb36b"/><stop offset="1" stop-color="#b8412f"/></linearGradient>'
def cover(x,y,s,r):
    return f'<rect x="{x}" y="{y}" width="{s}" height="{s}" rx="{r}" fill="url(#cv)"/><circle cx="{x+s*.62}" cy="{y+s*.4}" r="{s*.17}" fill="#ffe2bd"/><path d="M{x} {y+s*.72}q{s*.3} {-s*.2} {s*.55} 0t{s*.45} -{s*.05}V{y+s-r}q0 {r} {-r} {r}H{x+r}q{-r} 0 {-r} {-r}z" fill="#5b1f22"/>'

# ---------- the scene: a small island on the horizon, the UI island above it
def scene(w,h,hz,sun=True):
    import random; random.seed(7)
    stars="".join(f'<circle cx="{random.randint(0,w)}" cy="{random.randint(0,int(hz*.62))}" r="{random.choice([.8,1,1.3])}" fill="#fff" opacity="{random.choice([.18,.3,.45])}"/>' for _ in range(46))
    cx=w/2
    gl="".join(f'<rect class="gl" style="animation-delay:-{i*.7:.1f}s;transform-origin:{cx}px 0" x="{cx-(150-i*13)}" y="{hz+10+i*(h-hz-20)/8:.0f}" width="{2*(150-i*13)}" height="{2+i*.35:.1f}" rx="2" fill="#ffb067" opacity="{.62-i*.055:.2f}"/>' for i in range(8))
    d=f'''<linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0b0b10"/><stop offset=".55" stop-color="#251a22"/><stop offset=".85" stop-color="#7a3a24"/><stop offset="1" stop-color="#e07b2c"/></linearGradient>
<linearGradient id="sea" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#6a3322"/><stop offset=".25" stop-color="#2a1a1f"/><stop offset="1" stop-color="#0a0a0e"/></linearGradient>
<linearGradient id="pn" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#17171a"/><stop offset="1" stop-color="#0a0a0b"/></linearGradient>{COVER}'''
    b=f'''<defs>{d}</defs><rect width="{w}" height="{h}" fill="#0b0b10"/><rect width="{w}" height="{hz}" fill="url(#sky)"/>{stars}
<circle cx="{cx}" cy="{hz+8}" r="74" fill="#ffc27d"/>
<rect y="{hz}" width="{w}" height="{h-hz}" fill="url(#sea)"/>
<path d="M0 {hz}V{hz-26}q90 -34 190 -10t170 12q60 6 110 24z" fill="#4a2a28" opacity=".75"/><path d="M{w} {hz}V{hz-34}q-110 -28 -200 2t-190 32z" fill="#4a2a28" opacity=".75"/>
<path d="M{cx-120} {hz+3}q34 -40 92 -42q52 -2 84 18q34 6 64 24z" fill="#120d10"/>
<path d="M{cx-18} {hz-38}q-4 -30 8 -52" stroke="#120d10" stroke-width="5" fill="none"/><path d="M{cx-10} {hz-90}q-26 -12 -38 8q20 -6 38 -8q-18 6 -20 24q12 -14 20 -24q2 -20 26 -16q-18 4 -26 16q26 -4 32 14q-14 -10 -32 -14z" fill="#120d10"/>
{gl}'''
    return b
GL="@keyframes gl{0%,100%{transform:scaleX(1)}50%{transform:scaleX(.72)}}\n.gl{animation:gl 5s ease-in-out infinite}\n"

TEXT={
"tr":dict(hero="Gün batımında küçük bir ada. Üstündeki hap sırayla müziğe, Claude iznine, komut çubuğuna ve zamanlayıcıya büyüyor.",
 tag="Ekranının üstünde küçük bir ada",
 mem=f"{OLD_MB} kareden {OLD_MB-NEW_MB} tanesi düşüyor, kalan {NEW_MB} kare adanın hapı oluyor.",old="Electron sürümü, boşta",new="Rust ile baştan yazıldı, boşta",foot="Aynı ada, tarayıcı motoru yok. Her kare 1 MB bellek.",
 tiles="Altı kutucuk: müzik, şarkı sözleri, zamanlayıcı, pano geçmişi, telefon bağlantısı ve Claude durumu.",
 t=[("Müzik","Ne çalıyorsa oradan yönet"),("Eşzamanlı sözler","Şarkıyla birlikte akar"),("Zamanlayıcı","Adanın yanında balon"),("Pano geçmişi","Ara, sabitle, yapıştır"),("Telefon bağlantısı","Uçtan uca şifreli, aynı Wi-Fi’da"),("Claude durumu","İzni adadan ver")]),
"en":dict(hero="A small island at sunset. The pill above it grows into the music, a permission Claude asks for, the command bar and a timer.",
 tag="A small island at the top of your screen",
 mem=f"{OLD_MB-NEW_MB} of {OLD_MB} squares fall away; the {NEW_MB} that stay become the island’s pill.",old="the Electron version, idle",new="rewritten in Rust, idle",foot="The same island without a browser engine. Each square is 1 MB of memory.",
 tiles="Six tiles: music, lyrics, timer, clipboard history, phone link and Claude status.",
 t=[("Music","Control whatever is playing"),("Synced lyrics","They move with the song"),("Timer","A bubble beside the island"),("Clipboard history","Search, pin, paste"),("Phone link","End-to-end encrypted, same Wi-Fi"),("Claude status","Answer it from the island")])}

# ================= A  the island grows
W,H,D=1280,560,13.4
cx=W/2; T=54
S=(0,1.1,3.7,6.6,10,12.6)  # when each shape starts: clock, music, Claude, command bar, pill, clock
css=EQ+GL+island([(0,196,46,23),(S[1],520,112,34),(S[2],580,166,36),(S[3],540,206,36),(S[4],250,46,23),(S[5],196,46,23)],D,cx,T)
css+=show("a0",0,S[1],D)+"".join(show(f"a{i}",S[i],S[i+1],D) for i in range(1,5))
far=f"opacity:0;transform:translateX(-60px) scale(.5)"
css+=keys("bub",D,[(0,far),(S[4]+.25,far+";"+OPEN),(S[4]+.25+MORPH,"opacity:1;transform:none"),(S[5]-.1,"opacity:1;transform:none;"+CLOSE),(S[5]-.1+MORPH*.8,far),(D,far)])+f".bub{{transform-origin:{cx+158}px {T+23}px;opacity:0}}\n"
css+=keys("prs",D,[(0,"transform:none"),(S[3]-.75,"transform:none;"+EASE),(S[3]-.6,"transform:scale(.95);"+EASE),(S[3]-.25,"transform:none"),(D,"transform:none")])+f".prs{{transform-origin:{cx+135}px {T+126}px}}\n"
css+=keys("ch",D,[(0,"fill-opacity:0"),(S[3]+.5,"fill-opacity:0"),(S[3]+.58,"fill-opacity:1"),(D-1.5,"fill-opacity:1"),(D-1.4,"fill-opacity:0"),(D,"fill-opacity:0")])+".ch{fill-opacity:0}\n"
for i in (0,1): css+=keys(f"res{i}",D,[(0,"opacity:0;transform:translateY(10px)"),(S[3]+1.4+i*.07,"opacity:0;transform:translateY(10px);"+EASE),(S[3]+1.8+i*.07,"opacity:1;transform:none"),(D,"opacity:1;transform:none")])
css+=".isl{fill:url(#pn);stroke:#fff;stroke-opacity:.14}\n"
L=cx-260
UP=1.22  # the island is drawn larger than its scene, to stay readable in a README column
body=scene(W,H,430)+f'''<g transform="translate({cx} 42) scale({UP}) translate({-cx} {-T})"><clipPath id="in"><rect class="isl"/></clipPath><rect class="isl"/><g clip-path="url(#in)">
<g class="a0"><text x="{cx-74}" y="{T+30}" font-size="19" class="b">14:00</text><rect x="{cx+42}" y="{T+17}" width="28" height="13" rx="4" fill="none" stroke="#a5a5ae" stroke-width="1.5"/><rect x="{cx+44.5}" y="{T+19.5}" width="18" height="8" rx="2" fill="#f6f6f8"/></g>
<g class="a1">{cover(L+20,T+20,72,16)}<text x="{L+112}" y="{T+50}" font-size="21" class="b">{SONG}</text><text x="{L+112}" y="{T+76}" font-size="17" class="s">{ARTIST}</text>{eq(L+452,T+56,5,30)}</g>
<g class="a2"><circle cx="{cx-246}" cy="{T+44}" r="18" fill="#d97757"/><path d="M{cx-246} {T+33}v22M{cx-257} {T+44}h22M{cx-254} {T+36}l16 16M{cx-238} {T+36}l-16 16" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/><text x="{cx-214}" y="{T+40}" font-size="20" class="b">Claude izin istiyor</text><text x="{cx-214}" y="{T+65}" font-size="17" class="s">cargo test çalıştırılsın mı?</text>
<rect x="{cx-264}" y="{T+104}" width="258" height="44" rx="14" fill="#fff" fill-opacity=".12"/><text x="{cx-135}" y="{T+132}" font-size="17" text-anchor="middle" class="b">Reddet</text>
<g class="prs"><rect x="{cx+6}" y="{T+104}" width="258" height="44" rx="14" fill="{OR}"/><text x="{cx+135}" y="{T+132}" font-size="17" text-anchor="middle" class="b" style="fill:#1a0f04">İzin ver</text></g></g>
<g class="a3"><circle cx="{L+22}" cy="{T+34}" r="8" fill="none" stroke="#a5a5ae" stroke-width="2.4"/><path d="M{L+28} {T+40}l7 7" stroke="#a5a5ae" stroke-width="2.4" stroke-linecap="round"/><text x="{L+50}" y="{T+42}" font-size="22">{"".join(f'<tspan class="ch" style="animation-delay:{i*.08:.2f}s">{c}</tspan>' for i,c in enumerate("10 dk çay"))}</text><path d="M{L} {T+66}h520" stroke="#fff" stroke-opacity=".1"/>
<g class="res0"><rect x="{L}" y="{T+78}" width="520" height="56" rx="14" fill="#fff" fill-opacity=".14"/><circle cx="{L+32}" cy="{T+106}" r="11" fill="none" stroke="{OR}" stroke-width="2.6"/><path d="M{L+32} {T+100}v6l4 3" stroke="{OR}" stroke-width="2.4" fill="none" stroke-linecap="round"/><text x="{L+60}" y="{T+102}" font-size="18" class="b">Çay, 10 dakika</text><text x="{L+60}" y="{T+123}" font-size="15" class="s">Zamanlayıcı · 14:10’da biter</text>
</g><g class="res1"><text x="{L+60}" y="{T+172}" font-size="17" class="s">Not al: 10 dk çay</text><rect x="{L+23}" y="{T+157}" width="17" height="20" rx="4" fill="none" stroke="#a5a5ae" stroke-width="2"/></g></g>
<g class="a4">{cover(cx-117,T+8,30,15)}<text x="{cx-76}" y="{T+30}" font-size="17" class="b">{SONG}</text>{eq(cx+76,T+23,5,18)}</g></g>
<g class="bub"><rect x="{cx+135}" y="{T}" width="104" height="46" rx="23" fill="url(#pn)" stroke="#fff" stroke-opacity=".14"/><circle cx="{cx+159}" cy="{T+23}" r="10" fill="none" stroke="#fff" stroke-opacity=".18" stroke-width="3"/><path d="M{cx+159} {T+13}a10 10 0 1 1 -8 4" fill="none" stroke="{OR}" stroke-width="3" stroke-linecap="round"/><text x="{cx+176}" y="{T+29}" font-size="17" class="b">9:58</text></g></g>'''
for lang,t in TEXT.items():
    save(f"hero.{lang}.svg",W,H,css,body+f'<text x="56" y="{H-44}" font-size="60" class="b">Nesos</text><text x="{W-56}" y="{H-46}" font-size="25" text-anchor="end" style="fill:#e9d8cc">{t["tag"]}</text>',t["hero"])

# ================= B  the memory
D=7; css=""; cols,rows=35,5; s,g=24,7
x0=(W-(cols*(s+g)-g))/2; y0=206
keep={(c,2) for c in range(13,13+NEW_MB)}
kept=[]; falling={}
for r in range(rows):
    for c in range(cols):
        x=x0+c*(s+g); y=y0+r*(s+g); q=f'<rect x="{x:.0f}" y="{y}" width="{s}" height="{s}" rx="7"/>'
        if (c,r) in keep: kept.append(q)
        else: falling.setdefault(round(((1-abs(c-17)/17)*.95+((c*7+r*11)%9)*.05)/.06),[]).append(q)
cells=[f'<g class="o" style="animation-delay:{k*.035:.3f}s">{"".join(v)}</g>' for k,v in sorted(falling.items())]+[f'<g class="k">{"".join(kept)}</g>']
kx=x0+13*(s+g); kw=NEW_MB*(s+g)-g; ky=y0+2*(s+g)
here="opacity:1;transform:none"
css+=keys("o",D,[(0,here),(1.1,here+";animation-timing-function:cubic-bezier(.5,0,.85,.5)"),(1.7,"opacity:0;transform:translateY(46px)"),(5.45,"opacity:0;transform:translateY(-22px);"+EASE),(6,here),(D,here)])+".o{fill:#4a4a53}\n"
css+=keys("k",D,[(0,"fill:#4a4a53"),(1,"fill:#4a4a53;"+INOUT),(1.6,f"fill:{OR}"),(5.5,f"fill:{OR};"+INOUT),(6.2,"fill:#4a4a53"),(D,"fill:#4a4a53")])
thin="opacity:0;transform:scale(.9,.6)"
css+=keys("pl",D,[(0,thin),(2.3,thin+";"+OPEN),(2.3+MORPH,here),(5.2,here+";"+CLOSE),(5.2+MORPH*.7,thin),(D,thin)])+f".pl{{opacity:0;transform-origin:{kx+kw/2:.0f}px {ky+s/2}px}}\n"
up,down="opacity:0;transform:translateY(-34px)","opacity:0;transform:translateY(34px)"
css+=keys("n1",D,[(0,here),(1.2,here+";"+INOUT),(1.6,up),(5.3,up),(5.31,down),(5.55,down+";"+EASE),(6.05,here),(D,here)])
css+=keys("n2",D,[(0,down),(1.48,down+";"+EASE),(1.98,here),(5.25,here+";"+INOUT),(5.65,up),(D,up)])+".n2{opacity:0}\n"
for lang,t in TEXT.items():
    body=f'''<rect width="{W}" height="{H}" fill="#101013"/>
<g class="n1"><text x="{x0}" y="150"><tspan font-size="80" class="b">{OLD_MB} MB</tspan><tspan dx="26" font-size="27" class="s">{t["old"]}</tspan></text></g>
<g class="n2"><text x="{x0}" y="150"><tspan font-size="80" class="b" style="fill:{OR}">{NEW_MB} MB</tspan><tspan dx="26" font-size="27" class="s">{t["new"]}</tspan></text></g>
<rect class="pl" x="{kx-22:.0f}" y="{ky-20}" width="{kw+44}" height="{s+40}" rx="32" fill="#000" stroke="#fff" stroke-opacity=".2"/>
{"".join(cells)}
<text x="{x0}" y="{H-92}" font-size="28" class="b">Nesos 1.4</text><text x="{x0}" y="{H-56}" font-size="24" class="s">{t["foot"]}</text>'''
    save(f"memory.{lang}.svg",W,H,css,body,t["mem"])

# ================= D  tiles
D=6.4
def tile(x,y,w,h,inner,t,sub): return f'<g transform="translate({x} {y})"><rect width="{w}" height="{h}" rx="28" fill="#1b1b1f"/>{inner}<text x="28" y="{h-52}" font-size="25" class="b">{t}</text><text x="28" y="{h-22}" font-size="20" class="s">{sub}</text></g>'
lines=("Işıklar karşı kıyıda","Vapur ağır ağır döner","Bir martı daha uyanır","Sabah olur birazdan")
css=EQ+roll("ly",4,34,D,1)+roll("cl",4,44,D,.3)
dim,lit="fill:#5c5c66","fill:#f6f6f8"
for i in range(5):  # row i is sung from its own roll to the next; row 4 is row 0 again
    a,b=1+(i-1)*D/4,1+i*D/4
    k=[(0,lit if i==0 else dim)]+([(a,dim+";"+INOUT),(a+.5,lit)] if i else [])+([(b,lit+";"+INOUT),(b+.5,dim)] if i<4 else [])
    css+=keys(f"l{i}",D,k+[(D,lit if i==4 else dim)])
css+=keys("fl",D,[(0,"opacity:0;transform:scale(.7)"),(.3,"opacity:0;transform:scale(.7);"+OPEN),(.3+MORPH,here),(1.4,here+";"+INOUT),(2.4,"opacity:1;transform:translateX(252px)"),(5.4,"opacity:1;transform:translateX(252px);"+INOUT),(5.8,"opacity:0;transform:translateX(252px) scale(.7)"),(5.81,"opacity:0;transform:scale(.7)"),(D,"opacity:0;transform:scale(.7)")])+".fl{transform-origin:96px 84px}\n"
css+=keys("rg",D,[(0,"stroke-dashoffset:0;animation-timing-function:linear"),(5.7,"stroke-dashoffset:231;"+INOUT),(D,"stroke-dashoffset:0")])+".rg{stroke-dasharray:264;transform:rotate(-90deg)}\n"
css+=keys("prs",D,[(0,"transform:none"),(3.4,"transform:none;"+EASE),(3.52,"transform:scale(.94);"+EASE),(3.85,"transform:none"),(D,"transform:none")])+".prs{transform-origin:271px 117px}\n"
lyr="".join(f'<text class="l{i}" x="28" y="{66+i*34}" font-size="22">{lines[i%4]}</text>' for i in range(5))+"".join(f'<text x="28" y="{66+i*34}" font-size="22" style="fill:#5c5c66">{lines[i%4]}</text>' for i in (5,6))
clips="".join(f'<rect x="28" y="{30+i*44}" width="284" height="36" rx="11" fill="#fff" fill-opacity=".09"/><text x="44" y="{54+i*44}" font-size="17" class="s">{t}</text>' for i,t in enumerate(("Kapı kodu 4821","#f08a24","14:00 toplantı","cargo build")*2) if i<7)
g=22; 
for lang,t in TEXT.items():
    body=f'<defs>{COVER}<clipPath id="ck1"><rect x="0" y="42" width="430" height="98"/></clipPath><clipPath id="ck2"><rect x="0" y="26" width="360" height="126"/></clipPath><linearGradient id="ft" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1b1b1f"/><stop offset="1" stop-color="#1b1b1f" stop-opacity="0"/></linearGradient><linearGradient id="fb" x1="0" y1="1" x2="0" y2="0"><stop offset="0" stop-color="#1b1b1f"/><stop offset="1" stop-color="#1b1b1f" stop-opacity="0"/></linearGradient></defs><rect width="{W}" height="{H}" fill="#0e0e10"/>'
    body+=tile(30,30,460,239,f'{cover(28,28,100,22)}<text x="150" y="72" font-size="25" class="b">{SONG}</text><text x="150" y="100" font-size="18" class="s">{ARTIST}</text>{eq(384,78,5,40)}',*t["t"][0])
    body+=tile(512,30,390,239,f'<g clip-path="url(#ck1)"><g class="ly">{lyr}</g></g><rect x="20" y="41" width="350" height="8" fill="url(#ft)"/><rect x="20" y="135" width="350" height="6" fill="url(#fb)"/>',*t["t"][1])
    body+=tile(924,30,326,239,f'<g transform="translate(163 86)"><circle r="42" fill="none" stroke="#fff" stroke-opacity=".12" stroke-width="9"/><circle class="rg" r="42" fill="none" stroke="{OR}" stroke-width="9" stroke-linecap="round"/><text y="8" font-size="22" text-anchor="middle" class="b">9:58</text></g>',*t["t"][2])
    body+=tile(30,291,340,239,f'<g clip-path="url(#ck2)"><g class="cl">{clips}</g></g><rect x="20" y="25" width="300" height="5" fill="url(#ft)"/><rect x="20" y="145" width="300" height="8" fill="url(#fb)"/>',*t["t"][3])
    body+=tile(392,291,460,239,f'<rect x="60" y="24" width="72" height="124" rx="15" fill="none" stroke="#f6f6f8" stroke-width="4"/><rect x="284" y="40" width="128" height="84" rx="10" fill="none" stroke="#f6f6f8" stroke-width="4"/><path d="M264 140h168" stroke="#f6f6f8" stroke-width="5" stroke-linecap="round"/><path d="M146 84h124" stroke="#5c5c66" stroke-width="3" stroke-dasharray="3 9" stroke-linecap="round"/><g class="fl"><rect x="74" y="64" width="44" height="40" rx="9" fill="{OR}"/><path d="M80 98l11 -14l8 9l5 -5l9 10z" fill="#5a2c04"/></g>',*t["t"][4])
    body+=tile(874,291,376,239,f'<circle cx="50" cy="54" r="22" fill="#d97757"/><path d="M50 41v26M37 54h26M41 45l18 18M59 45l-18 18" stroke="#fff" stroke-width="2.6" stroke-linecap="round"/><text x="88" y="50" font-size="19" class="b">Claude izin istiyor</text><text x="88" y="73" font-size="16" class="s">cargo test</text><rect x="28" y="96" width="154" height="42" rx="14" fill="#fff" fill-opacity=".12"/><text x="105" y="123" font-size="17" text-anchor="middle">Reddet</text><g class="prs"><rect x="194" y="96" width="154" height="42" rx="14" fill="{OR}"/><text x="271" y="123" font-size="17" text-anchor="middle" class="b" style="fill:#1a0f04">İzin ver</text></g>',*t["t"][5])
    save(f"tiles.{lang}.svg",W,H,css,body,t["tiles"])
