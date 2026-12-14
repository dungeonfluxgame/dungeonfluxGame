"""Bake the original courtyard wolf in metres facing +Z. Standalone art tool.
Rebuild with Python, numpy and scikit-image from the project root.
"""
from pathlib import Path
import numpy as np
from skimage.measure import marching_cubes

# Cosine-smoothed unions of tapered sections, with finer sampling at the head.
step = 0.0075
origin = np.array([-0.235, -0.04, -1.015])
grid = np.mgrid[0:65, 0:165, 0:275].astype(np.float32)
x, y, z = (grid * step + origin[:, None, None, None]).astype(np.float32)
x = np.abs(x)
surface = np.ones_like(x)
def part(center, radii, tilt=0., join=0.032, taper=0.):
    global surface
    a,b,c = center
    w,h,d = radii
    v=(y-b)*np.cos(tilt)+(z-c)*np.sin(tilt)
    u=(z-c)*np.cos(tilt)-(y-b)*np.sin(tilt)
    t=np.maximum(0.35,1+v/h*taper)
    sd=(np.sqrt(((x-a)/(w*t))**2+(v/h)**2+(u/d)**2)-1)*min(radii)
    surface=np.minimum(surface,sd) - np.maximum(0,join-np.abs(surface-sd))**2/(4*join)
def link(a,b,width,deep=None,join=0.026,taper=0.):
    m=np.mean([a,b],axis=0)
    part(m,(width,np.linalg.norm(np.subtract(b,a))*0.59,deep or width),np.arctan2(b[2]-a[2],b[1]-a[1]),join,taper)

# Rib cage, sloped loin and withers.
part((0,.576,.129),(.157,.191,.381),-.08,.062)
part((0,.597,-.239),(.132,.14,.252),.1,.065)
part((0,.681,-.069),(.102,.102,.393),-.05,.045)
part((0,.6,.289),(.164,.228,.189),.27,.045)
part((0,.743,.39),(.159,.28,.177),.698,.046,-.14)
part((0,.78,.33),(.146,.155,.178),.3,.033)
part((0,.62,.455),(.098,.144,.076),-.1,.02,.32)
part((0,.878,.531),(.136,.143,.172),0,.04)
part((.082,.824,.528),(.073,.089,.125),-.12,.022)
link((.085,.755,.424),(.097,.884,.573),.051,.079,.022,.36)
link((.045,.822,.708),(.087,.925,.553),.028,.044,.011,.05)
part((0,.841,.683),(.071,.068,.147),.14,.014)
part((0,.803,.728),(.076,.046,.124),.055,.011)
part((0,.811,.835),(.051,.037,.035),.11,.006)
part((0,.753,.676),(.065,.045,.161),.13,.008)
part((.08,1.013,.5),(.062,.126,.055),-.14,.018,-.56)
# Bushy tail descending behind the hocks.
link((0,.651,-.387),(0,.475,-.685),.084,.077,.038,-.10)
link((0,.54,-.62),(0,.223,-.86),.085,.096,.052,-.43)
link((0,.326,-.798),(0,.208,-.944),.039,.049,.014,-.53)
# Haunch, stifle, hock and pastern. Contralateral motion is added in the renderer.
part((.093,.522,-.325),(.09,.211,.121),.18,.042)
link((.107,.565,-.365),(.106,.328,-.236),.075,.095,.023,-.31)
link((.107,.375,-.256),(.109,.186,-.426),.046,.062,.019,-.27)
link((.106,.245,-.423),(.107,.049,-.386),.029,.032,.013,-.05)
part((.106,.598,.248),(.073,.192,.125),-.15,.033)
link((.107,.59,.304),(.107,.342,.204),.063,.078,.026,-.13)
link((.107,.405,.222),(.107,.113,.276),.039,.049,.024,-.25)
link((.107,.156,.268),(.107,.045,.291),.033,.036,.015)
for paw in [.308,-.367]:
    part((.106,.045,paw),(.049,.044,.075),.2,.013)
    for toe in (.077,.105,.133):
        part((toe,.029,paw+.042-abs(.105-toe)*.26),(.02,.027,.043),.14,.006)
verts, faces, norm, _ = marching_cubes(surface,0)
verts=verts*step+origin
# Adaptive spatial decimation. Keep facial features and paw articulation.
stride=np.where((verts[:,2]>.48),.012,np.where(verts[:,1]<.122,.015,.026))
cell=np.c_[np.round(verts/stride[:,None]),stride]
unique,idx=np.unique(cell,axis=0,return_inverse=True)
idx=idx.ravel()
def average(values):
    return np.stack([np.bincount(idx,v)/np.bincount(idx) for v in values.T],axis=1)
p=average(verts)
n=average(-norm)
n/=np.maximum(1.e-5,np.linalg.norm(n,axis=1))[:,None]
f=idx[faces]
f=f[(f[:,0]!=f[:,1])&(f[:,1]!=f[:,2])&(f[:,2]!=f[:,0])]
x,y,z=p.T
x=abs(x)
# Countershading, saddle, charcoal guard hairs, silver muzzle and cheek markings.
def smooth(v):return np.clip(v,0.,1.)
rng=np.random.default_rng(27)
grit=rng.uniform(-.042,.042,len(p))
coat=.23 + grit
coat+=.12*smooth((.62-y)*6)-.16*smooth((y-.57-.086*np.sin(z*8)+grit)*6)
coat+=.15*smooth((z-.28)*5)*smooth((.85-y)*14)
coat-=.19*smooth((.41-y)*5)*smooth((-z-.57)*6)
coat+=.22*smooth((z-.425)*9)*smooth((.896-y)*16)
coat-=.29*smooth((z-.68)*8)
coat+=.18*smooth((z-.615)*12)*smooth((y-.835)*25)
coat-=.07*smooth((.065-x)*18)*smooth((z-.37)*6)
coat+=.17*np.exp(-((z-.644)/.038)**2-((y-.93)/.021)**2)
coat-=.27*np.exp(-((z-.647)/.044)**2-((y-.881)/.022)**2)
coat=np.clip(coat,.025,.63)
coat[(z>.816)&(y>.777)]=.012
coat[(z>.679)&(abs(y-.76+(z-.7)*.073)<.009)]=.015
coat[(y>1.052)&(z>.47)]=.037
coat[(y>.996)&(z>.515)&(x>.043)&(x<.115)]=.17
coat[y<.018]*=.54
# Anchor short overlapping tufts to the withers, flank, ruff and tail.
points=list(p)
norms=list(n)
colours=list(coat)
triangles=list(f)
for j in range(len(p)):
    if y[j]<.355 and z[j]>-.57 or z[j]>.58 or y[j]>.977 or rng.random()>.52:continue
    l=rng.uniform(.031,.069)*(.62 if z[j]<.22 else 1.15)
    grain=np.array([0,-.8 if z[j]>.25 or z[j]<-.43 else -.32,-.81])
    grain-=n[j]*np.dot(n[j],grain)
    u=np.cross(n[j],grain)
    if np.linalg.norm(u)<.2: continue
    u*=.009/np.linalg.norm(u)
    tip=p[j]+grain*l+n[j]*l*.3
    a=len(points)
    points.extend([p[j]-u-.003*n[j],p[j]+u-.003*n[j],tip])
    norms.extend([n[j]]*3)
    colours.extend([coat[j]*.9,coat[j]*1.03,coat[j]*1.45])
    triangles.append([a,a+1,a+2])
# Small inset sockets, amber irises and black pupils.
for sign in (-1,1):
    for off,radius,code in [(0,.021,244),(.008,.014,245),(.013,.009,244),(.019,.003,246)]:
        anchor=np.array([sign*(.079+off*.54),.886+(.004 if code==246 else 0),.646+off*.8])
        a=len(points)
        for i in range(7):
            for j in range(10):
                angle=j*np.pi/5
                v=np.pi*i/6
                d=np.array([np.sin(v)*np.cos(angle),np.cos(v),np.sin(v)*np.sin(angle)])
                points.append(anchor+radius*d*np.array([1.,.74,1.]))
                norms.append(d)
                colours.append(code/255.)
                if i:
                    b=a+10*i+j
                    c=a+10*i+(j+1)%10
                    triangles.extend([[b,c,c-10],[b,c-10,b-10]])
assert len(points)<65535 and np.max(triangles)<len(points)
data=np.zeros(len(points),dtype=[('p','<i2',(3,)),('n','i1',(3,)),('c','u1')])
data['p']=np.rint(np.array(points)*10000)
data['n']=np.rint(np.array(norms)*126)
data['c']=np.rint(np.array(colours)*255)
path=Path('assets/battle/models/timber-wolf.mesh')
path.write_bytes(len(points).to_bytes(4,'little')+data.tobytes()+np.array(triangles,dtype='<u2').tobytes())
print(len(points),len(triangles),path.stat().st_size)
