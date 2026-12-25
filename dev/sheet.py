import sys,glob
from PIL import Image
pre,a,b,out=sys.argv[1],int(sys.argv[2]),int(sys.argv[3]),sys.argv[4]
ps=sorted(glob.glob(pre+'-*.png'),key=lambda p:int(p.rsplit('-',1)[1][:-4]))[a-1:b]
ims=[Image.open(p).convert('RGB') for p in ps]
s=Image.new('RGB',(sum(i.width for i in ims)+10*len(ims),max(i.height for i in ims)),'#888'); x=0
for i in ims: s.paste(i,(x,0)); x+=i.width+10
s.save(out)
