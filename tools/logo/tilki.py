# Kankord logosu: kulaklıklı tilki. blender -b -P tilki.py -- <çıktı.png> <boyut> <örnek> <kip: tam|bas>
import bpy, sys, math, numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree
import openvdb as vdb
A = sys.argv[sys.argv.index('--')+1:]; OUT, SIZE, SPP, MODE = A[0], int(A[1]), int(A[2]), A[3]
bpy.ops.wm.read_factory_settings(use_empty=True); sc = bpy.context.scene
def lin(h): h=h.lstrip('#'); c=[int(h[i:i+2],16)/255 for i in (0,2,4)]; return np.array([x/12.92 if x<=.04045 else ((x+.055)/1.055)**2.4 for x in c])
MOR, MAVI, CAM, PEMBE, BEYAZ, KOYU = map(lin, ('#6A35F0','#3E7BFF','#1FD8F2','#E93BE0','#F6F4FF','#17132E'))
# ---- SDF yardımcıları
def ell(P, c, r, rot=0, ax='y'):
    q = P - np.array(c)
    if rot:
        a = math.radians(rot); ca, sa = math.cos(a), math.sin(a); x, z = q[...,0].copy(), q[...,2].copy()
        q = q.copy(); q[...,0] = ca*x + sa*z; q[...,2] = -sa*x + ca*z
    r = np.array(r); k0 = np.linalg.norm(q/r, axis=-1); k1 = np.linalg.norm(q/(r*r), axis=-1); return k0*(k0-1)/np.maximum(k1,1e-6)
def cone(P, a, b, ra, rb, sy=1.0):  # yuvarlak koni a->b, y yönünde basık
    P = P.copy(); a, b = np.array(a,float), np.array(b,float); my = a[1]; P[...,1] = (P[...,1]-my)/sy + my
    ab = b-a; L = ab@ab; t = np.clip(((P-a)@ab)/L, 0, 1); return (np.linalg.norm(P-a-t[...,None]*ab, axis=-1) - (ra+(rb-ra)*t))*min(1,sy)
def smin(a, b, k): h = np.clip(.5+.5*(b-a)/k, 0, 1); return b*(1-h)+a*h - k*h*(1-h)
def smax(a, b, k): return -smin(-a, -b, k)
def head(P):
    S = P.copy(); S[...,0] = np.abs(S[...,0])
    d = ell(S, (0,.05,.18), (.98,.86,.80))
    d = smin(d, ell(S, (.44,-.14,-.16), (.60,.58,.42)), .26)
    d = smin(d, cone(S, (.55,-.10,-.20), (1.12,-.10,-.74), .36, .035, .62), .15)
    d = smin(d, cone(S, (.42,-.14,-.34), (.74,-.16,-.90), .28, .03, .62), .12)      # yanak ucu
    d = smin(d, cone(S, (0,-.52,-.24), (0,-1.30,-.40), .43, .165), .22)             # burun
    d = smin(d, ell(S, (0,-.66,-.55), (.27,.42,.17)), .14)                          # çene
    ear = cone(S, (.58,.08,.62), (.90,.08,1.74), .52, .045, .46)
    ear = smax(ear, -cone(S, (.65,-.20,.84), (.865,-.055,1.50), .25, .02, .50), .04)          # kulak içi oyuk
    return smin(d, ear, .16)
def mesh_from(f, lo, hi, h, name):
    n = [int((b-a)/h)+1 for a,b in zip(lo,hi)]; g = np.stack(np.meshgrid(*[a+np.arange(k)*h for a,k in zip(lo,n)], indexing='ij'), -1).astype(np.float32)
    D = np.concatenate([f(s) for s in np.array_split(g, 8)], 0).astype(np.float32); G = vdb.FloatGrid(1.0); G.copyFromArray(D); v, t, q = G.convertToPolygons(0.0, 0.0)
    v = v*h + np.array(lo); m = bpy.data.meshes.new(name); m.from_pydata(v.tolist(), [], [tuple(int(i) for i in x[::-1]) for x in q] + [tuple(int(i) for i in x[::-1]) for x in t]); m.update()
    o = bpy.data.objects.new(name, m); sc.collection.objects.link(o); m.shade_smooth()
    s = o.modifiers.new('s','SMOOTH'); s.factor = .5; s.iterations = 4; return o, v
def color(o, C):
    a = o.data.color_attributes.new('renk','FLOAT_COLOR','POINT'); a.data.foreach_set('color', np.c_[np.clip(C,0,1), np.ones(len(C))].astype(np.float32).ravel())
def mat(name, col=None, rough=.38, coat=.35, emit=0, metal=0, sss=0):
    m = bpy.data.materials.new(name); m.use_nodes = True; b = m.node_tree.nodes['Principled BSDF']; b.inputs['Roughness'].default_value = rough; b.inputs['Coat Weight'].default_value = coat; b.inputs['Coat Roughness'].default_value = .18; b.inputs['Metallic'].default_value = metal
    if col is None:
        n = m.node_tree.nodes.new('ShaderNodeVertexColor'); n.layer_name = 'renk'; m.node_tree.links.new(n.outputs[0], b.inputs['Base Color'])
        if emit: m.node_tree.links.new(n.outputs[0], b.inputs['Emission Color']); b.inputs['Emission Strength'].default_value = emit
    else:
        b.inputs['Base Color'].default_value = (*col,1)
        if emit: b.inputs['Emission Color'].default_value = (*col,1); b.inputs['Emission Strength'].default_value = emit
    return m
ss = lambda a,b,x: (lambda t: t*t*(3-2*t))(np.clip((x-a)/(b-a),0,1))
mix = lambda a,b,t: a*(1-t[:,None]) + b*t[:,None]
def grad(v, s=1.0):  # sol alt mor-pembe -> sağ üst camgöbeği
    t = np.clip((v[:,0]*.62 + v[:,2]*.55)/(2.2*s) + .31, 0, 1); C = mix(np.tile(MOR,(len(v),1)), np.tile(MAVI,(len(v),1)), ss(.12,.55,t)); return mix(C, np.tile(CAM,(len(v),1)), ss(.50,1.0,t))
M_RENK = mat('renk', emit=.10); M_KOYU = mat('koyu', KOYU, rough=.12, coat=1); M_MAT = mat('mat', lin('#221C45'), rough=.5, coat=.1); M_UC = mat('uc', lin('#5B3FD6'), rough=.45, coat=.2); M_BEYAZ = mat('beyaz', BEYAZ, emit=.25); M_ISIK = mat('isik', np.array([1,1,1.]), emit=2.2)
# ---- kafa
o, v = mesh_from(head, (-1.45,-1.6,-1.15), (1.45,1.15,2.05), .022, 'kafa'); C = grad(v); x, y, z = np.abs(v[:,0]), v[:,1], v[:,2]
C = mix(C, np.tile(PEMBE,(len(v),1)), .55*ss(.35,1.15,-v[:,0])*ss(.35,-.35,z))
line = -.33 + .36*np.clip((x-.10)/.85,0,1)**.9; w = ss(.035,-.035, z-line) * ss(.02,.10, x + np.clip((-.33-z)*1.2,-.02,1)*1.0 + .02*(y>-1.0)); w = np.maximum(w, ss(-.40,-.46,z)*(y<-.2)); w *= (y < .45)
C = mix(C, np.tile(BEYAZ,(len(v),1)), w)
a_, b_ = np.array((.655,.86)), np.array((.868,1.50)); q_ = np.c_[x,z]; t_ = np.clip(((q_-a_)@(b_-a_))/((b_-a_)@(b_-a_)),0,1); d_ = np.linalg.norm(q_-a_-t_[:,None]*(b_-a_),axis=1)-(.235*(1-t_)+.015)
inner = ss(.012,-.012,d_)*(y<.09); C = mix(C, mix(np.tile(lin('#5A2FB8'),(len(v),1)), np.tile(lin('#1D1548'),(len(v),1)), ss(1.45,.95,z)), inner)
color(o, C); o.data.materials.append(M_RENK)
bvh = BVHTree.FromPolygons([Vector(p) for p in v], [tuple(p.vertices) for p in o.data.polygons])
def on(x, z, off=0): h = bvh.ray_cast(Vector((x,-4,z)), Vector((0,1,0))); return h[0] + h[1]*off, h[1]
def tube(pts, r, m, name, cyc=False, radii=None, res=6):
    c = bpy.data.curves.new(name,'CURVE'); c.dimensions = '3D'; c.bevel_depth = r; c.bevel_resolution = res; c.use_fill_caps = True; s = c.splines.new('NURBS' if not cyc else 'POLY'); s.points.add(len(pts)-1)
    for i,p in enumerate(pts): s.points[i].co = (*p,1); s.points[i].radius = radii[i] if radii else 1
    s.use_cyclic_u = cyc; s.use_endpoint_u = True; s.order_u = 4; s.resolution_u = 12; ob = bpy.data.objects.new(name, c); sc.collection.objects.link(ob)
    dg = bpy.context.evaluated_depsgraph_get(); me = bpy.data.meshes.new_from_object(ob.evaluated_get(dg)); bpy.data.objects.remove(ob); ob = bpy.data.objects.new(name, me); sc.collection.objects.link(ob); me.shade_smooth(); me.materials.clear(); me.materials.append(m)
    if m.name == 'renk': vv = np.array([p.co for p in me.vertices]); color(ob, grad(vv, 1.35))
    return ob
def ball(c, r, m, rot=(0,0,0)):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=32, location=c, rotation=rot); b = bpy.context.object; b.scale = r; bpy.ops.object.shade_smooth(); b.data.materials.append(m); return b
# ---- yüz
for s in (-1,1):
    p, n = on(.43*s, .10); q = n.to_track_quat('-Y','Z').to_euler(); e = ball(p - n*.02, (.215,.085,.20), M_KOYU, q); e.rotation_euler.rotate_axis('Y', math.radians(16*s))
    l = ball(p + n*.004 + Vector((0,0,.225)), (.26,.10,.095), M_RENK, q); l.rotation_euler.rotate_axis('Y', math.radians(5*s)); vv = np.array([l.matrix_basis @ q_.co for q_ in l.data.vertices]); color(l, grad(vv))
    h, hn = on(.43*s+.05, .125, .075); ball(h, (.052,.03,.058), M_ISIK, hn.to_track_quat('-Y','Z').to_euler()); h, hn = on(.43*s-.06, .02, .07); ball(h, (.026,.018,.026), M_ISIK, hn.to_track_quat('-Y','Z').to_euler())
    tube([on(s*a, b, .012)[0] for a,b in ((.27,.475),(.37,.545),(.50,.56),(.61,.515))], .042, M_BEYAZ, 'kas', radii=[.6,1.1,1.1,.5])
    tube([on(s*a, b, .004)[0] for a,b in ((0,-.52),(.07,-.60),(.19,-.60),(.30,-.51),(.345,-.44))], .024, M_KOYU, 'agiz', radii=[1,1,1,1,.7])
p,_ = on(0,-.33); ball((0,p.y+.03,-.335), (.165,.115,.115), M_KOYU); ball((-.045,p.y-.075,-.28), (.045,.02,.022), M_ISIK)
tube([on(0,z,.004)[0] for z in (-.42,-.46,-.50,-.53)], .022, M_KOYU, 'cizgi')
# ---- kulaklık
R = 1.24
tube([(R*math.sin(a), .22, .02+R*1.06*math.cos(a)) for a in np.linspace(-1.50,1.50,40)], .105, M_RENK, 'bant')
def cup(s):
    for dx, r, d, m in ((1.06,.40,.16,M_MAT),(1.22,.44,.20,M_RENK),(1.345,.30,.08,M_RENK)):
        bpy.ops.mesh.primitive_cylinder_add(vertices=96, radius=r, depth=d, location=(s*dx,.05,-.02), rotation=(0,math.pi/2,0)); b = bpy.context.object; b.scale = (1.15,1,1); bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
        bv = b.modifiers.new('b','BEVEL'); bv.width = min(d*.48,.085); bv.segments = 8; bpy.ops.object.modifier_apply(modifier='b'); bpy.ops.object.shade_smooth(); b.data.materials.append(m)
        if m is M_RENK: vv = np.array([p.co for p in b.data.vertices]); t = ss(-.45,.40,vv[:,2]); color(b, mix(np.tile(PEMBE,(len(vv),1)), np.tile(CAM,(len(vv),1)), t) if r>.4 else mix(np.tile(MOR,(len(vv),1)), np.tile(MAVI,(len(vv),1)), t))
cup(-1); cup(1)
import os
ACI = float(os.environ.get('ACI', 0)); Y = -1 if ACI < 0 else 1   # mikrofon görünen yanda durur
mp = Vector((.60*Y,-1.12,-.86)); tube([(1.25*Y,-.10,-.36),(1.27*Y,-.42,-.66),(1.08*Y,-.82,-.86),tuple(mp)], .045, M_RENK, 'mikrofon'); b = ball(mp, (.20,.125,.125), M_UC, (0,math.radians(8*Y),math.radians(35*Y)))
# ---- konuşma balonu
if MODE == 'tam':
    r, c = 1.93, (0,.95,.22); pts = []
    a0, a1 = math.radians(218), math.radians(246)
    for a in np.linspace(a1, a0+2*math.pi, 150): pts.append((c[0]+r*math.cos(a), c[1], c[2]+r*math.sin(a)))
    p0, p1 = np.array(pts[-1]), np.array(pts[0]); tip = np.array((-1.72, c[1], -1.86))
    def soft(a, b, t, n=10): return [tuple((1-u)**2*a + 2*u*(1-u)*t + u*u*b) for u in np.linspace(0,1,n)]
    k = .86; pts += soft(p0+(tip-p0)*k, p1+(tip-p1)*k, tip)
    tube(pts, .135, M_RENK, 'balon', cyc=True, res=10)
# ---- kafayı yana çevir (balon ve ışık yerinde kalır): beşinci değer yerine ortam değişkeni ACI (derece)
if ACI:
    from mathutils import Matrix
    for ob in list(sc.collection.objects):
        if ob.type == 'MESH' and not ob.name.startswith('balon'):
            bpy.context.view_layer.update(); ob.matrix_world = Matrix.Rotation(math.radians(7), 4, 'X') @ Matrix.Rotation(math.radians(-ACI), 4, 'Z') @ ob.matrix_world
# ---- ışık, kamera, çizim
def area(loc, size, power, col=(1,1,1), tgt=(0,0,.2)):
    l = bpy.data.lights.new('a','AREA'); l.energy = power; l.size = size; l.color = col; ob = bpy.data.objects.new('a', l); ob.location = loc; ob.rotation_euler = (Vector(tgt)-Vector(loc)).to_track_quat('-Z','Y').to_euler(); sc.collection.objects.link(ob)
area((-3.2,-5.5,4.2), 3.2, 520, (1,.97,1)); area((4.5,-4.0,1.0), 3.0, 170, (.75,.92,1)); area((0,-5,-3.5), 4, 90, (.9,.75,1)); area((3.0,3.5,4.0), 2.5, 520, (.45,.9,1)); area((-3.8,3.0,1.5), 2.5, 420, (1,.45,.95))
w = bpy.data.worlds.new('w'); sc.world = w; w.use_nodes = True; w.node_tree.nodes['Background'].inputs[0].default_value = (.55,.6,.9,1); w.node_tree.nodes['Background'].inputs[1].default_value = .35
cam = bpy.data.cameras.new('c'); co = bpy.data.objects.new('c', cam); sc.collection.objects.link(co); sc.camera = co; cam.lens = 85
full = MODE == 'tam'; tgt = Vector((-.03,0,.14 if full else .33)); co.location = Vector((-.9,-12.5,1.15)) ; co.rotation_euler = (tgt-co.location).to_track_quat('-Z','Y').to_euler(); cam.lens = 94 if full else 118
sc.render.engine = 'CYCLES'; sc.cycles.samples = SPP; sc.cycles.use_denoising = True; sc.render.film_transparent = True; sc.view_settings.view_transform = 'Standard'; sc.render.resolution_x = sc.render.resolution_y = SIZE; sc.render.image_settings.color_mode = 'RGBA'; sc.render.filepath = OUT
try:
    pr = bpy.context.preferences.addons['cycles'].preferences; pr.compute_device_type = 'OPTIX'; pr.get_devices(); [setattr(d,'use',d.type=='OPTIX') for d in pr.devices]; sc.cycles.device = 'GPU'
except Exception as e: print('GPU yok', e)
bpy.ops.render.render(write_still=True)
if len(A) > 4: bpy.ops.wm.save_as_mainfile(filepath=A[4])
