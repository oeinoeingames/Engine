"""Build the original mechanical astronomical instrument used by the SDK demo.
Run with Blender in background mode. Only exported interchange files ship.
"""
import bpy
import bmesh
from math import pi, tau, cos, sin, exp, sqrt
from pathlib import Path
from sys import argv

root = Path(__file__).resolve().parents[1] / "examples/orrery/assets"
if "--" in argv:
    root = Path(argv[argv.index("--")+1]).resolve()
root.mkdir(parents=True, exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
scene.name = "Transit"
scene.render.fps = 24
scene.frame_start = 0
scene.frame_end = 144


def material(name, color, metal, roughness, glow=None):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    shader = m.node_tree.nodes["Principled BSDF"]
    shader.inputs["Base Color"].default_value = (*color, 1)
    shader.inputs["Roughness"].default_value = roughness
    shader.inputs["Metallic"].default_value = metal
    if glow:
        shader.inputs["Emission Color"].default_value = (*glow[:3], 1)
        shader.inputs["Emission Strength"].default_value = glow[3]
    return m


brass = material("Polished brass", (0.86, 0.47, 0.16), .94, .20)
gold = material("Champagne", (.98, .67, .30), .83, .31)
navy = material("Midnight enamel", (.023, .064, .10), .51, .27)
ebony = material("Burnished steel", (.036, .048, .063), .83, .30)
ceramic = material("Porcelain", (.82, .90, .86), .11, .27)
ice = material("Blue plasma", (.07, .60, .8), .09, .24, (.044, .74, 1., 3.2))
amber = material("Amber filament", (.86, .21, .05), .12, .22, (1., .2, .012, 4.))
world = material("Ocean enamel", (1., 1., 1.), .34, .19)
# Generate a small hand-designed equirectangular dial for the UV sphere.
im = bpy.data.images.new("Celestial chart", width=256, height=128, alpha=False)
chart = []
for y in range(128):
    lat = (y + .5) / 128 * pi - pi/2
    for x in range(256):
        u = (x + .5) * tau / 256
        s = sin(3*u+2*sin(lat*4))+cos(5*lat+sin(u*6))+.56*sin(u*10+lat*9)+.3*cos(lat*31-u*7)
        c = (.015, .38, .37) if s>.63 else (.008, .064, .18)
        if abs(s-.63)<.12:
            c = (.17, .70, .57)
        if x%32==0 or y%16==0:
            c = tuple(channel*.55 + tint*.45 for channel,tint in zip(c,(.45, .73, .83)))
        if (x*47+y*11)%173==0:
            c=(.98,.86,.56)
        chart.extend((*c,1))
im.pixels = chart
im.filepath_raw=str(root/"chart.png")
im.file_format="PNG"
im.save()
s = world.node_tree.nodes.new("ShaderNodeTexImage")
s.image=im
world.node_tree.links.new(s.outputs["Color"],world.node_tree.nodes["Principled BSDF"].inputs["Base Color"])


def group(name):
    obj = bpy.data.objects.new(name, None)
    scene.collection.objects.link(obj)
    return obj


def attach(obj, parent, mat, name, smooth=False):
    obj.name = name
    obj.parent = parent
    obj.data.materials.append(mat)
    for face in obj.data.polygons:
        face.use_smooth = smooth
    return obj


def ball(parent, name, pos, size, mat, segments=16):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=segments, ring_count=segments//2, radius=size, location=pos)
    return attach(bpy.context.object,parent,mat,name,True)


def ring(parent, radius, half, depth, y, mat, start=0, span=tau, steps=80):
    # Extruded radial sectors. An eight-sided profile catches thin bevel highlights.
    bevel=min(half,depth)*.32
    cross=[(-half+bevel,-depth),(half-bevel,-depth),(half,-depth+bevel),(half,depth-bevel),
           (half-bevel,depth),(-half+bevel,depth),(-half,depth-bevel),(-half,-depth+bevel)]
    n=max(1,round(steps*span/tau))
    closed=span==tau
    vertices=[]
    for i in range(n+int(not closed)):
        a=start+span*i/n
        for r,t in cross:
            vertices.append(((radius+r)*cos(a),y+t,(radius+r)*sin(a)))
    faces=[]
    for i in range(n):
        j=(i+1)%n if closed else i+1
        for k in range(8):
            q=(k+1)%8
            faces.append((8*i+k,8*i+q,8*j+q,8*j+k))
    if not closed:
        faces.extend([list(range(8)),list(range(n*8,n*8+8))])
    mesh=bpy.data.meshes.new("Precision arc")
    mesh.from_pydata(vertices,[],faces)
    bm=bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm,faces=bm.faces[:])
    bm.to_mesh(mesh)
    bm.free()
    obj=bpy.data.objects.new("Arc",mesh)
    scene.collection.objects.link(obj)
    return attach(obj,parent,mat,"Arc")


def combine(parent):
    # One mesh per moving group. Each distinct shader remains a material slot.
    children=list(parent.children)
    bpy.ops.object.select_all(action='DESELECT')
    for o in children:
        o.select_set(True)
    bpy.context.view_layer.objects.active=children[0]
    bpy.ops.object.join()
    parent.children[0].name=parent.name+" body"


def spin(obj, base, axis, turns, phase=0):
    obj.rotation_mode='XYZ'
    for i in range(25):
        v=list(base)
        v[axis]+=phase+turns*tau*i/24
        obj.rotation_euler=v
        obj.keyframe_insert(data_path='rotation_euler',frame=6*i)


outer=group("Meridian")
ring(outer,1.365,.094,.083,0,navy)
for r in (1.268,1.46):
    ring(outer,r,.019,.096,0,brass)
for side in (-1,1):
    ring(outer,1.417,.006,.008,side*.087,ice)
for i in range(48):
    a=tau*i/48
    major=i%4==0
    ring(outer,1.349,.046 if major else .026,.01,-.09,gold if major else ceramic,a-.007,.014)
    if major:
        ring(outer,1.365,.072,.022,.09,ceramic,a+.046,tau/12-.092)
        ring(outer,1.468,.01,.071,0,gold,a+.11,.307)
for i in range(4):
    a=i*pi/2
    pos=(1.361*cos(a),-.056,1.361*sin(a))
    ball(outer,"Bearing",pos,.128,brass)
    ball(outer,"Crown",(pos[0],-.158,pos[2]),.061,amber)
combine(outer)
spin(outer,(.103,0.,.05),1,1)

inner=group("Equatorial drive")
ring(inner,1.082,.068,.065,0,brass)
ring(inner,1.084,.043,.009,-.069,ebony)
for i in range(8):
    a=tau*i/8
    ring(inner,1.08,.014,.011,-.08,ice,a+.05,tau/8-.10)
    ring(inner,1.093,.051,.022,.079,navy,a+.045,tau/8-.09)
    ball(inner,"Pin",(1.088*cos(a),-.079,1.088*sin(a)),.038,gold,12)
for i in (-1,1):
    ball(inner,"Moon",(0.,0.,1.084*i),.136,ceramic)
    ball(inner,"Gemstone",(0.,-.108,1.084*i),.069,ice)
combine(inner)
spin(inner,(0.36,0.,0.),2,1,.54)

orbit=group("Lunar plane")
ring(orbit,.839,.028,.033,0,gold)
ring(orbit,.786,.009,.008,0,amber)
ball(orbit,"Luna",(.839,0,0),.127,ceramic)
ball(orbit,"Comet",(-.839,0,0),.096,brass)
combine(orbit)
spin(orbit,(.87,0.,-.33),1,-2)

globe=group("Planet")
ball(globe,"Blue marble",(0,0,0),.531,world,48)
spin(globe,(.10,.25,0.),2,-1)
cage=group("Globe axis")
ring(cage,.556,.024,.035,0,gold)
ring(cage,.601,.008,.012,0,ice)
for i in (-1,1):
    ball(cage,"Pole",(0,0,.579*i),.049,brass)
combine(cage)
cage.rotation_euler=(0.,-.39,1.02)

# A skinned two-joint escapement with a luminous pointer.
arm=bpy.data.armatures.new("Drive mechanism")
rig=bpy.data.objects.new("Escapement",arm)
scene.collection.objects.link(rig)
bpy.context.view_layer.objects.active=rig
rig.select_set(True)
bpy.ops.object.mode_set(mode='EDIT')
base=arm.edit_bones.new("Pivot")
base.head=(0,-.616,0)
base.tail=(0,-.616,.36)
tip=arm.edit_bones.new("Needle")
tip.parent=base
tip.head=base.tail
tip.tail=(0,-.616,.69)
bpy.ops.object.mode_set(mode='OBJECT')
for name,z,length,width,shade,bone in [
    ("Hand",.18,.36,.025,gold,"Pivot"),("Upper",.512,.32,.016,ceramic,"Needle"),
    ("Signal",.661,.10,.037,amber,"Needle")]:
    bpy.ops.mesh.primitive_cube_add(size=1,location=(0,-.616,z))
    obj=attach(bpy.context.object,rig,shade,name)
    obj.dimensions=(2*width,.038,length)
    bpy.ops.object.transform_apply(location=True,rotation=True,scale=True)
    if name == "Upper":
        # Linear point colors on a single arm segment. The OBJ exporter
        # converts the same attribute to the conventional sRGB vertex data.
        color = obj.data.color_attributes.new(name="Enamel", type="FLOAT_COLOR", domain="POINT")
        for vert in obj.data.vertices:
            color.data[vert.index].color=(.09,.65,.91,1.) if vert.co.z>.512 else (1.,.84,.52,1.)
    if name == "Signal":
        # Keyed radial pulse in the needle's local frame, before skinning.
        obj.shape_key_add(name="Basis")
        pulse=obj.shape_key_add(name="Flare")
        for v in pulse.data:
            v.co.x *= 2.5
            v.co.z += .052 if v.co.z>.661 else -.015
        for frame in range(0,145,12):
            pulse.value=1. if frame%24 else 0.
            pulse.keyframe_insert(data_path="value",frame=frame)
    obj.modifiers.new("Bones","ARMATURE").object=rig
    weights=obj.vertex_groups.new(name=bone)
    weights.add(list(range(len(obj.data.vertices))),1.,'REPLACE')
for j,name in enumerate(("Pivot","Needle")):
    pb=rig.pose.bones[name]
    pb.rotation_mode='XYZ'
    for i in range(25):
        pb.rotation_euler.z=(.53*sin(i*tau/12)) if j else i*tau/24
        pb.keyframe_insert(data_path="rotation_euler",frame=i*6)
ball(None,"Hand mount",(0,-.64,0),.084,brass)
ball(None,"Pivot light",(0,-.713,0),.042,ice)
scene.frame_set(0)
bpy.ops.object.select_all(action='DESELECT')
bpy.ops.export_scene.gltf(filepath=str(root/"orrery.glb"),export_format="GLB",export_animations=True,
    export_frame_range=True,export_animation_mode='SCENE',export_frame_step=2,export_anim_scene_split_object=False,
    export_skins=True,export_force_sampling=True,export_vertex_color="ACTIVE",
    export_morph=True,export_morph_normal=True,export_morph_animation=True)
bpy.ops.wm.obj_export(filepath=str(root/"orrery.obj"),export_pbr_extensions=True,path_mode="RELATIVE",
    export_triangulated_mesh=True,export_materials=True,export_colors=True)

# Procedural linear radiance panorama of a studio with three rectangular lights.
width,height=512,256
panorama=bpy.data.images.new("Softboxes",width=width,height=height,float_buffer=True,alpha=False)
pixels=[]
for y in range(height):
    lat=pi*((y+.5)/height-.5)
    for x in range(width):
        u=(x+.5)*tau/width-pi
        h=sin(lat)
        sky=[.042+.35*max(0,h),.061+.53*max(0,h),.103+.72*max(0,h)]
        ground=[.105,.099,.089]
        value=sky if h>-.06 else ground
        for angle,elevation,w,d,power in [
            (-2.37,.51,.43,.48,(12.,8.5,5.8)),
            (-.53,.41,.23,.62,(4.5,8.,13.)),
            (1.66,.17,.42,.34,(7.1,6.9,6.5))]:
            t=max(abs((u-angle+pi)%tau-pi)/w,abs(lat-elevation)/d)
            weight=max(0.,min(1.,(1.-t)*28.))+.12*exp(-t*t*1.7)
            value=[a+b*weight for a,b in zip(value,power)]
        pixels.extend((*value,1))
panorama.pixels.foreach_set(pixels)
panorama.filepath_raw=str(root/"studio.hdr")
panorama.file_format='HDR'
panorama.save()
