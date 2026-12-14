"""Bake the initiative animals, facing +Z. Requires NumPy and scikit-image."""
from pathlib import Path
from struct import pack

import numpy as np
from skimage.measure import marching_cubes

OUT = Path(__file__).resolve().parents[1] / "assets" / "battle" / "models" / "wildlife"


def bake(species):
    bird = species == "rook"
    dog = species == "hound"
    cat = species == "tabby"
    rat = species == "rat"
    origin = np.array([-.53, -.02, -.38] if bird else [-.16, -.02, -.85])
    dims = (190, 55, 120) if bird else (56, 116, 240)
    pitch = .0058
    grid = np.indices(dims, dtype=np.float32)
    x, y, z = grid * pitch + origin[:, None, None, None]
    x = abs(x)
    field = np.ones_like(x)

    def form(cx, cy, cz, w, h, d, tilt=0., blend=.016, taper=0.):
        nonlocal field
        v = (y-cy)*np.cos(tilt) + (z-cz)*np.sin(tilt)
        u = (z-cz)*np.cos(tilt) - (y-cy)*np.sin(tilt)
        t = np.maximum(.25, 1+taper*v/h)
        distance = (np.sqrt(((x-cx)/(w*t))**2+(v/h)**2+(u/d)**2)-1)*min(w,h,d)
        field = np.minimum(field,distance)-np.maximum(0,blend-abs(field-distance))**2/(4*blend)

    def link(x, y, z, yy, zz, w, d, taper=0.):
        form(x,(y+yy)/2,(z+zz)/2,w,np.hypot(yy-y,zz-z)*.6,d,
             np.arctan2(zz-z,yy-y),.011,taper)

    if bird:
        form(0,.122,-.02,.079,.078,.154)
        form(0,.17,.112,.058,.061,.072)
        link(0,.18,.145,.16,.253,.022,.022,-.68)
        form(.049,.184,.145,.012,.011,.011,blend=.003)
        form(.035,.128,-.216,.047,.016,.119)
        form(.17,.15,-.006,.153,.026,.1)
        for i in range(9):
            form(.221+.029*i,.145,-.089+.017*i,.041,
                 .011,.111-.004*i,blend=.003)

        link(.033,.088,-.02,.054,-.126,.01,.01)
    else:
        belt = .18 if rat else .29
        form(0,belt,-.042,.106 if dog else .094,.123,.257,blend=.032)
        form(0,belt,.136,.097,.139,.14,blend=.026)
        form(0,belt,-.18,.105,.116,.126,blend=.033)
        # Haunch, hock and paws, with elbows facing the opposite way to the knees.
        link(.057,belt,-.189,belt*.53,-.126,.052,.073,-.25)
        link(.059,belt*.6,-.133,belt*.29,-.24,.034,.041,-.25)
        link(.059,belt*.35,-.236,.026,-.202,.019,.021)
        link(.057,belt,.154,belt*.6,.105,.042,.061,-.31)
        link(.059,belt*.66,.112,.028,.161,.022,.026,-.2)
        for paw in (.179,-.185):
            form(.059,.024,paw,.031,.022,.054)
        head = .26 if rat else .438
        link(0,belt,.128,head,.261,.081,.093)
        form(0,head,.272,.09,.094,.103)
        if dog:
            form(.09,.418,.245,.034,.091,.061,-.28,.01,.23)
            link(0,.416,.301,.395,.45,.05,.044,-.19)
            form(0,.375,.376,.044,.023,.073)
            link(0,.323,-.264,.392,-.44,.026,.032,-.13)
            link(0,.376,-.42,.485,-.543,.021,.024,-.56)
        elif cat:
            form(.056,.517,.253,.038,.063,.041,-.2,.009,-.69)
            form(.029,.407,.345,.035,.032,.03,blend=.009)
            form(0,.42,.375,.017,.012,.013,blend=.002)
            link(0,.303,-.257,.28,-.494,.031,.03)
            link(0,.28,-.48,.357,-.718,.028,.026,-.28)
        else:
            form(.066,.334,.231,.026,.054,.042,-.47,.006)
            link(0,.272,.303,.195,.44,.051,.05,-.64)
            link(0,.192,-.268,.063,-.513,.019,.021,-.26)
            link(0,.064,-.506,.058,-.759,.012,.013,-.33)
        form(.068,head+.018,.338,.014,.014,.016,blend=.003)

    verts, faces, norm, _ = marching_cubes(field,0.)
    verts = verts*pitch + origin
    stride = np.where(verts[:,2] > (.1 if bird else .235), .015 if bird else .013, .025)
    if bird:
        stride = np.where(abs(verts[:,0])>.1,.021,stride)
    idx = np.unique(np.c_[np.round(verts/stride[:,None]),stride],axis=0,
                    return_inverse=True)[1].ravel()

    def grouped(values):
        return np.stack([np.bincount(idx,v)/np.bincount(idx) for v in values.T],axis=1)

    p = grouped(verts)
    n = grouped(-norm)
    n /= np.maximum(1.e-6,np.linalg.norm(n,axis=1))[:,None]
    f = idx[faces]
    f = f[(f[:,0]!=f[:,1])&(f[:,1]!=f[:,2])&(f[:,2]!=f[:,0])]
    x, y, z = p.T
    x = abs(x)
    if bird:
        coat = np.tile([.033,.042,.062],(len(x),1))
        coat[(x>.14)&(np.sin(x*216)>.6)] = [.08,.1,.13]
        coat[(z>.179)&(x<.03)] = [.142,.106,.059]
        coat[(z>.084)&(z<.125)&(y<.164)] = [.23,.22,.20]
    else:
        base = [.55,.276,.108] if dog else ([.51,.175,.048] if cat else [.17,.11,.088])
        coat = np.tile(base,(len(x),1))
        if dog:
            coat[((y>.29)&(z<.1))|((x>.081)&(y>.37))] = [.052,.028,.017]
            coat[((z>.14)&(y<.34))|(y<.078)|((x<.019)&(z>.29))|(z<-.495)] = [.76,.695,.6]
        if cat:
            coat[(y>.38)&(y<.422)&(z>.353)] = [.71,.55,.38]
            coat[(np.sin((z+y*.25)*79)>.4)&(y>.255)] *= .29
            coat[(z>.15)&(y<.27)|(y<.054)] = [.82,.69,.49]
        if rat:
            coat[(z<-.315)|(y<.035)|((x>.048)&(y>.341))] = [.36,.17,.13]
        coat[(z>(.377 if cat else .433))|(np.abs(y-head-.018)<.013)&(z>.325)&(x>.061)] = [.01,.008,.004]
    coat *= np.random.default_rng(6).uniform(.89,1.1,(len(x),1))
    OUT.mkdir(exist_ok=True)
    with (OUT / (species+".mesh")).open("wb") as out:
        out.write(pack("<I",len(p)))
        vertices = np.empty(len(p),dtype=[("position","<3i2"),("normal","3i1"),("coat","3u1")])
        vertices["position"] = np.round(p*10000)
        vertices["normal"] = np.round(n*126)
        vertices["coat"] = np.round(coat*255)
        out.write(vertices.tobytes())
        out.write(f.astype("<u2").tobytes())


for animal in ("tabby","hound","rat","rook"):
    bake(animal)
