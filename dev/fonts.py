"""Preview fonts only: Noto CJK renamed and given SimSun-like line metrics (1.14 em)."""
import os, sys
from fontTools.ttLib import TTFont, TTCollection
out = os.path.expanduser("~/.fonts/mdpack-preview"); os.makedirs(out, exist_ok=True)
N = "/usr/share/fonts/opentype/noto/"
def pick(path):
    col = TTCollection(path, lazy=True)
    for f in col.fonts:
        if "SC" in (f["name"].getDebugName(1) or "") and "Mono" not in f["name"].getDebugName(1): return f
def make(src, zh, en, slant=False):
    f = pick(src); n = f["name"]; n.names = [r for r in n.names if r.nameID not in (1,2,3,4,6,16,17,21,22)]
    for pid,eid,lid,name in ((3,1,0x409,en),(3,1,0x804,zh)):
        for i,v in ((1,name),(2,"Regular"),(3,en+" preview"),(4,name),(6,en.replace(" ",""))): n.setName(v,i,pid,eid,lid)
    u = f["head"].unitsPerEm; a, d, g = int(.859*u), int(.141*u), int(.14*u)
    h, o = f["hhea"], f["OS/2"]
    h.ascent, h.descent, h.lineGap = a, -d, g
    o.sTypoAscender, o.sTypoDescender, o.sTypoLineGap = a, -d, g
    o.usWinAscent, o.usWinDescent = a + g // 2, d + g - g // 2
    o.fsSelection &= ~(1 << 7)
    f["CFF "].cff.fontNames[0] = en.replace(" ","")
    f.save(f"{out}/{en}.otf"); print(zh, flush=True)
make(N+"NotoSerifCJK-Regular.ttc", "宋体", "SimSun")
make(N+"NotoSansCJK-Medium.ttc", "黑体", "SimHei")
make(N+"NotoSerifCJK-Light.ttc" if os.path.exists(N+"NotoSerifCJK-Light.ttc") else N+"NotoSerifCJK-Medium.ttc", "楷体", "KaiTi")
