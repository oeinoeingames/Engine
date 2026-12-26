"""Build editable Prism Vault scenes and export their runtime model sources.

Run with Blender in background mode. Pass an optional export folder after --.
Use --preview to render a room view, or --blend to save the editable room scene.
Coordinates in this script use the game's Y-up convention.
"""

import math
from pathlib import Path
import sys

import bpy
from mathutils import Vector


ART = Path(__file__).resolve().parent
ARGS = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
OUTPUT = next((Path(argument).resolve() for argument in ARGS if not argument.startswith("--")), ART)
PLINTHS = (
    ("Amber", -2.8, 1.5),
    ("Cyan", 2.8, -0.65),
    ("Violet", -2.7, -3.8),
)


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 30
    scene.frame_end = 90
    return scene


def world_point(x, y, z):
    return (x, -z, y)


def linear(value):
    return value / 12.92 if value <= 0.04045 else ((value + 0.055) / 1.055) ** 2.4


def material(name, rgb, metal=0.0, rough=0.56, glow=0.0):
    color = tuple(linear(int(rgb[index:index + 2], 16) / 255) for index in (0, 2, 4)) + (1.0,)
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    mat.diffuse_color = color
    shader = mat.node_tree.nodes.get("Principled BSDF")
    shader.inputs["Base Color"].default_value = color
    shader.inputs["Metallic"].default_value = metal
    shader.inputs["Roughness"].default_value = rough
    shader.inputs["Emission Color"].default_value = color
    shader.inputs["Emission Strength"].default_value = glow
    return mat


def palette():
    return {
        "Shadow": material("Deep ink", "172130", rough=0.72),
        "Floor": material("Blue basalt", "405669", metal=0.1),
        "Floor light": material("Blue basalt light", "4B6575", metal=0.1),
        "Floor dark": material("Blue basalt dark", "3A4B60", metal=0.1),
        "Panel": material("Glazed teal", "366072", metal=0.2),
        "Panel light": material("Glazed teal light", "507986", metal=0.2),
        "White": material("Chalk enamel", "A3B8B5", metal=0.16),
        "Brass": material("Brushed brass", "B38A53", metal=0.63, rough=0.38),
        "Gold": material("Pale gold", "E9CA8D", metal=0.48, rough=0.34),
        "Lamp": material("Porcelain light", "C9F4F1", rough=0.26, glow=1.35),
        "Amber": material("Amber signal", "F7AE5C", rough=0.33, glow=1.25),
        "Cyan": material("Cyan signal", "65D9DF", rough=0.33, glow=1.15),
        "Violet": material("Violet signal", "B69CFA", rough=0.33, glow=1.3),
    }


def set_mat(obj, mat):
    obj.data.materials.append(mat)
    return obj


def box(name, position, size, mat, bevel=0.0):
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=world_point(*position))
    obj = bpy.context.object
    obj.name = name
    obj.scale = (size[0], size[2], size[1])
    if bevel:
        bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
        modifier = obj.modifiers.new("Machined edges", "BEVEL")
        modifier.width = min(bevel, min(size) * 0.46)
        modifier.segments = 1
        bpy.ops.object.modifier_apply(modifier=modifier.name)
    return set_mat(obj, mat)


def polygon_mesh(name, vertices, faces, mat):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([world_point(*p) for p in vertices], [], faces)
    mesh.update()
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    return set_mat(obj, mat)


def upright_profile(name, points, front, back, mat):
    count = len(points)
    vertices = [(x, y, z) for z in (front, back) for x, y in points]
    faces = [tuple(range(count)), tuple(reversed(range(count, 2 * count)))]
    for index in range(count):
        following = (index + 1) % count
        faces.append((following, index, index + count, following + count))
    return polygon_mesh(name, vertices, faces, mat)


def radial(name, x, y, z, radius, height, mat, sides=8):
    bpy.ops.mesh.primitive_cylinder_add(
        vertices=sides, radius=radius, depth=height,
        location=world_point(x, y, z), rotation=(0.0, 0.0, math.pi / sides),
    )
    obj = bpy.context.object
    obj.name = name
    return set_mat(obj, mat)


def join(name, objects, origin=(0.0, 0.0, 0.0)):
    bpy.ops.object.select_all(action="DESELECT")
    for obj in objects:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = objects[0]
    bpy.ops.object.join()
    merged = bpy.context.object
    merged.name = name
    merged.data.name = name
    bpy.context.scene.cursor.location = world_point(*origin)
    bpy.ops.object.origin_set(type="ORIGIN_CURSOR")
    bpy.ops.object.transform_apply(location=False, rotation=True, scale=True)
    return merged


def floor(mat):
    box("Foundation", (0, -0.15, 0), (12, 0.26, 14), mat["Shadow"])
    for column in range(6):
        for row in range(7):
            key = ("Floor", "Floor light", "Floor", "Floor dark")[(7 * column + 3 * row + column * row) % 4]
            x = column * 2 - 5
            z = row * 2 - 6
            box("Stone paving", (x, -0.053, z), (1.97, 0.1, 1.97), mat[key], 0.025)

    for direction in (-1, 1):
        box("Aisle inlay", (direction * 0.89, 0.005, 0.00), (0.027, 0.013, 13.6), mat["Brass"])
        box("Aisle border", (direction * 0.99, 0.005, 0.00), (0.022, 0.013, 13.6), mat["Shadow"])
        box("Perimeter border", (direction * 5.37, 0.005, 0.00), (0.033, 0.013, 13.8), mat["Brass"])
        for z in range(-6, 7, 2):
            box("Aisle dash", (direction * 0.94, 0.008, z), (0.08, 0.016, 0.19), mat["Gold"])

    for color, x, z in PLINTHS:
        near_aisle = math.copysign(1.04, x)
        length = abs(x - near_aisle)
        center = (x + near_aisle) / 2
        box(color + " floor conduit", (center, 0.012, z), (length, 0.018, 0.13), mat["Shadow"], 0.007)
        box(color + " energized trace", (center, 0.021, z), (length, 0.01, 0.018), mat[color])
        for offset in (-0.29, 0.29):
            box(color + " conduit terminal", (near_aisle, 0.01, z + offset),
                (0.16, 0.02, 0.064), mat[color], 0.006)


def sides(mat):
    for direction in (-1, 1):
        wall = direction * 5.97
        box("Side retaining wall", (wall, 2.37, 0), (0.14, 4.74, 14), mat["Shadow"])
        for z in (-5.6, -2.8, 0, 2.8, 5.6):
            box("Inset onyx wall field", (direction * 5.87, 2.23, z),
                (0.11, 4.16, 2.66), mat["Panel"], 0.055)
            box("Raised ceramic wainscot", (direction * 5.79, 0.82, z),
                (0.14, 1.11, 2.36), mat["Floor dark"], 0.065)
            box("Upper ceramic field", (direction * 5.80, 3.11, z),
                (0.11, 1.78, 2.34), mat["Panel light"], 0.027)
            box("Light housing", (direction * 5.72, 2.05, z),
                (0.21, 0.22, 1.62), mat["Shadow"], 0.035)
            box("Diffused wall luminaire", (direction * 5.59, 2.05, z),
                (0.05, 0.07, 1.44), mat["Lamp"], 0.018)
            for offset in (-0.93, 0.93):
                box("Panel fasteners", (direction * 5.70, 3.82, z + offset),
                    (0.09, 0.079, 0.079), mat["Brass"], 0.016)
        for z in (-6.9, -4.2, -1.4, 1.4, 4.2, 6.9):
            box("Wall buttress", (direction * 5.76, 2.4, z), (0.44, 4.71, 0.21), mat["White"], 0.047)
            box("Brass kick plate", (direction * 5.61, 0.29, z), (0.48, 0.54, 0.29), mat["Brass"], 0.048)
        box("Side cornice", (direction * 5.67, 4.28, 0), (0.54, 0.22, 13.94), mat["White"], 0.04)
        box("Sill", (direction * 5.72, 0.14, 0), (0.43, 0.28, 13.94), mat["Shadow"], 0.03)

    box("Rear wall", (0, 2.37, 6.96), (12, 4.74, 0.12), mat["Shadow"])
    for x in (-4.8, -2.4, 0, 2.4, 4.8):
        box("Rear acoustic panel", (x, 2.32, 6.87), (2.16, 4.16, 0.10), mat["Panel"], 0.04)
        box("Rear light fitting", (x, 2.85, 6.77), (1.42, 0.075, 0.05), mat["Lamp"], 0.012)


def canopy(mat):
    for left, right in ((-6.0, -3.34), (-2.54, 6.0)):
        box("Roof deck", ((left + right) / 2, 4.75, 0),
            (right - left, 0.18, 14), mat["Shadow"])
    for z in (-5.85, 5.85):
        box("Roof end cap", (-2.94, 4.75, z), (0.8, 0.18, 2.3), mat["Shadow"])
    for x in (-3.38, -2.50):
        box("Daylight slot rim", (x, 4.62, 0),
            (0.19, 0.16, 9.55), mat["Brass"], 0.02)
    for z in (-3.5, -2.33, -1.17, 0, 1.17, 2.33, 3.5):
        box("Daylight slot louver", (-2.94, 4.70, z),
            (0.86, 0.14, 0.17), mat["Panel light"], 0.02)
    for side in (-1, 1):
        for x in (2.4, 4.35):
            box("Suspended ceiling baffle", (side * x, 4.55, 0),
                (0.29, 0.20, 13.9), mat["Floor"], 0.045)
        box("Collected skylight rail", (side * 1.41, 4.52, 0),
            (0.12, 0.16, 13.4), mat["Brass"], 0.023)
        box("Skylight light bar", (side * 1.16, 4.62, 0),
            (0.06, 0.075, 13.4), mat["Lamp"], 0.021)
    for z in (-5.6, -2.8, 0, 2.8, 5.6):
        box("Transverse ceiling stiffener", (0, 4.42, z),
            (11.8, 0.15, 0.2), mat["Panel light"], 0.045)
        box("Recessed skylight panel", (0, 4.63, z),
            (1.95, 0.10, 1.89), mat["Panel"], 0.05)
        box("Overhead luminous diffuser", (0, 4.55, z),
            (1.53, 0.075, 1.71), mat["Lamp"], 0.041)


def portal(mat):
    def surround(width, shoulder, top, inset, z, depth, material_key):
        profile = [
            (-width, 0.0), (-width + inset, 0.0), (-width + inset, shoulder - inset / 2),
            (-width / 2 + inset, top - inset), (width / 2 - inset, top - inset),
            (width - inset, shoulder - inset / 2), (width - inset, 0.0),
            (width, 0.0), (width, shoulder), (width / 2, top),
            (-width / 2, top), (-width, shoulder),
        ]
        # The cap is the ring's outer loop, so orient the plane normal into the room.
        upright_profile("Vault portal edging", profile, z, z - depth, mat[material_key])

    box("Far wall left", (-3.6, 2.38, -6.94), (4.8, 4.76, 0.19), mat["Shadow"])
    box("Far wall right", (3.6, 2.38, -6.94), (4.8, 4.76, 0.19), mat["Shadow"])
    box("Header backing", (0, 3.84, -6.91), (2.8, 1.83, 0.23), mat["Shadow"])
    for x in (-5.12, -3.67, -2.22, 2.22, 3.67, 5.12):
        box("Portal wall panels", (x, 2.32, -6.77), (1.36, 4.43, 0.21), mat["Panel"], 0.055)
        for y in (0.86, 3.51):
            box("Portal wall facing", (x, y, -6.64), (1.17, 1.62, 0.11), mat["Panel light"], 0.027)
        box("Wall conduit cover", (x, 2.12, -6.59), (1.28, 0.16, 0.12), mat["White"], 0.024)

    surround(1.87, 3.22, 4.25, 0.38, -6.29, 0.44, "White")
    surround(1.55, 3.07, 3.92, 0.34, -6.47, 0.28, "Shadow")
    surround(1.41, 2.97, 3.76, 0.06, -6.41, 0.04, "Brass")
    for direction in (-1, 1):
        x = direction * 1.60
        box("Portal side luminous trim", (x, 1.65, -6.21), (0.068, 2.82, 0.06), mat["Lamp"], 0.016)
        box("Portal trim enclosure", (x, 0.12, -6.27), (0.31, 0.24, 0.39), mat["Brass"], 0.042)
        box("Passage side", (direction * 1.22, 1.35, -7.41), (0.13, 2.70, 1.2), mat["Shadow"])
        box("Passage light", (direction * 1.06, 1.64, -7.4), (0.035, 0.06, 1.04), mat["Lamp"], 0.01)
    box("Passage floor", (0, -0.08, -7.41), (2.49, 0.14, 1.2), mat["Floor"])
    box("Passage transom", (0, 2.86, -7.41), (2.5, 0.11, 1.2), mat["Panel"])
    box("Passage emissive terminus", (0, 1.39, -8.04), (2.43, 2.8, 0.10), mat["Lamp"])
    box("Passage threshold", (0, 0.008, -6.70), (2.44, 0.037, 0.27), mat["Brass"], 0.015)
    for color, x in (("Amber", -0.29), ("Cyan", 0), ("Violet", 0.29)):
        obj = box(color + " portal indicator", (x, 3.49, -6.56),
                  (0.16, 0.16, 0.11), mat[color], 0.033)
        obj.rotation_euler.y = math.pi / 4


def plinths(mat):
    for ordinal, (color, x, z) in enumerate(PLINTHS, start=1):
        radial(color + " floor disc", x, 0.012, z, 1.03, 0.023, mat["Shadow"])
        radial(color + " floor halo", x, 0.027, z, 0.92, 0.022, mat["Brass"])
        radial(color + " floor stele", x, 0.040, z, 0.86, 0.022, mat["Floor dark"])
        radial(color + " pedestal base", x, 0.115, z, 0.61, 0.17, mat["White"])
        radial(color + " pedestal stem", x, 0.401, z, 0.47, 0.51, mat["Panel"])
        radial(color + " pedestal shoulder", x, 0.669, z, 0.61, 0.14, mat["White"])
        radial(color + " pedestal edge", x, 0.746, z, 0.60, 0.041, mat[color])
        radial(color + " pedestal cover", x, 0.788, z, 0.56, 0.043, mat["Shadow"])
        radial(color + " prism receptacle", x, 0.809, z, 0.33, 0.022, mat["Brass"], 6)
        for dot in range(ordinal):
            offset = (dot - (ordinal - 1) / 2) * 0.14
            radial(color + " identification studs", x + offset, 0.811, z + 0.403, 0.042, 0.029, mat[color], 6)
        for index in range(8):
            angle = index * math.tau / 8
            px, pz = x + 0.97 * math.sin(angle), z + 0.97 * math.cos(angle)
            ornament = box(color + " halo accents", (px, 0.037, pz), (0.09, 0.02, 0.055), mat[color], 0.008)
            ornament.rotation_euler.z = angle


def export(stem):
    bpy.ops.object.select_all(action="DESELECT")
    for obj in bpy.context.scene.objects:
        if obj.type == "MESH":
            obj.select_set(True)
    bpy.ops.export_scene.gltf(
        filepath=str(OUTPUT / (stem + ".glb")),
        export_format="GLB",
        use_selection=True,
        export_animation_mode="NLA_TRACKS",
        export_animations=True,
    )


def room():
    reset()
    mat = palette()
    floor(mat)
    sides(mat)
    canopy(mat)
    portal(mat)
    plinths(mat)
    # Keep the editable scene laid out as separate objects. Export compact mesh
    # batches for the runtime by joining each architectural section temporarily.
    if "--blend" in ARGS:
        bpy.ops.wm.save_as_mainfile(filepath=str(OUTPUT / "prism-vault.blend"))
    # A single static draw node with material batches also provides a stable
    # material-name lookup for scene overrides after a level reimport.
    join("VaultArchitecture", list(bpy.context.scene.objects))
    export("prism-vault")
    if "--preview" in ARGS:
        preview(mat)


def action(obj, name, keyframes):
    for frame, location, rotation, scale in keyframes:
        obj.location = world_point(*location)
        obj.rotation_euler = (0, 0, rotation)
        obj.scale = (scale, scale, scale)
        for field in ("location", "rotation_euler", "scale"):
            obj.keyframe_insert(data_path=field, frame=frame, group="Motion")

    data = obj.animation_data
    clip = data.action
    clip.name = name
    track = data.nla_tracks.new()
    track.name = name
    track.strips.new(name, 0, clip)
    data.action = None


def prism_mesh(mat):
    for key, color, emission in (
        ("Opal light", "E3FCFF", 0.36),
        ("Opal blue", "8BADC9", 0.16),
        ("Opal silver", "BACED9", 0.20),
    ):
        if key not in mat:
            mat[key] = material("Prism " + key, color, metal=0.28, rough=0.25, glow=emission)

    count = 6
    bands = ((0.28, 0.32, 0.0), (0.88, 0.225, 0.23))
    vertices = [(0.0, 0.05, 0.0)]
    for height, radius, rotation in bands:
        for index in range(count):
            angle = index * math.tau / count + rotation
            vertices.append((radius * math.sin(angle), height, radius * math.cos(angle)))
    tip = len(vertices)
    vertices.append((0.0, 1.16, 0.0))
    faces = []
    colors = []
    for index in range(count):
        lower = index + 1
        next_lower = (index + 1) % count + 1
        upper = lower + count
        next_upper = next_lower + count
        faces.extend([
            (0, next_lower, lower),
            (lower, next_lower, upper),
            (next_lower, next_upper, upper),
            (upper, next_upper, tip),
        ])
        colors.extend((index % 3, (index + 1) % 3, (index + 2) % 3, index % 3))

    # The hand-authored ring winds clockwise when viewed from above.
    crystal = polygon_mesh("PrismCore", vertices, faces, mat["Opal light"])
    crystal.data.materials.append(mat["Opal blue"])
    crystal.data.materials.append(mat["Opal silver"])
    for face, color in zip(crystal.data.polygons, colors):
        face.material_index = color
    return crystal


def prism():
    scene = reset()
    mat = palette()
    obj = prism_mesh(mat)
    action(obj, "Idle", [
        (0, (0, 0, 0), 0.0, 1.0),
        (30, (0, 0.10, 0), math.pi / 3, 1.0),
        (60, (0, 0, 0), 2 * math.pi / 3, 1.0),
        (90, (0, 0.10, 0), math.pi, 1.0),
        (120, (0, 0, 0), 4 * math.pi / 3, 1.0),
        (150, (0, 0.10, 0), 5 * math.pi / 3, 1.0),
        (180, (0, 0, 0), math.tau, 1.0),
    ])
    action(obj, "Aligned", [
        (0, (0, 0.10, 0), 0.0, 1.08),
        (15, (0, 0.26, 0), math.pi / 2, 1.15),
        (30, (0, 0.10, 0), math.pi, 1.08),
        (45, (0, 0.26, 0), 3 * math.pi / 2, 1.15),
        (60, (0, 0.10, 0), math.tau, 1.08),
    ])
    scene.frame_end = 180
    scene.frame_set(0)
    export("prism")


def gate_mesh(mat):
    objects = [
        box("Gate leaf", (0, 1.42, 0), (2.36, 2.76, 0.15), mat["Shadow"], 0.035),
        box("Gate central enamel", (0, 1.47, 0.092), (2.25, 2.44, 0.071), mat["Panel"], 0.052),
    ]
    for direction in (-1, 1):
        x = direction * 1.03
        objects.append(box("Gate edge runner", (x, 1.44, 0.145),
                           (0.11, 2.57, 0.061), mat["Brass"], 0.022))
        for y in (0.44, 2.47):
            objects.append(box("Gate end stop", (direction * 0.91, y, 0.14),
                               (0.34, 0.14, 0.04), mat["White"], 0.022))
    for radius, mat_key, z in ((0.81, "Shadow", 0.15), (0.68, "Brass", 0.18), (0.59, "Panel light", 0.21)):
        profile = [(0, 1.56 - radius), (radius * 0.73, 1.56),
                   (0, 1.56 + radius), (-radius * 0.73, 1.56)]
        objects.append(upright_profile("Gate diamond", profile, z, z - 0.04, mat[mat_key]))
    for color, x in (("Amber", -0.20), ("Cyan", 0), ("Violet", 0.20)):
        indicator = box(color + " gate status", (x, 1.56, 0.24), (0.10, 0.10, 0.044), mat[color], 0.018)
        indicator.rotation_euler.y = math.pi / 4
        objects.append(indicator)
    return join("GateLeaf", objects)


def gate():
    scene = reset()
    mat = palette()
    obj = gate_mesh(mat)
    action(obj, "Open", [
        (0, (0, 0, 0), 0.0, 1.0),
        (6, (0, 0.08, 0), 0.0, 1.0),
        (36, (0, 2.94, 0), 0.0, 1.0),
    ])
    scene.frame_set(0)
    export("gate")


def point_at(obj, position):
    direction = Vector(world_point(*position)) - obj.location
    obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def preview(mat):
    scene = bpy.context.scene
    door = gate_mesh(mat)
    door.location = world_point(0, 0, -6.70)
    for color, x, z in PLINTHS:
        obj = prism_mesh(mat)
        obj.location = world_point(x, 0.87, z)
    bpy.ops.object.camera_add(location=world_point(0, 1.58, 5.6))
    scene.camera = bpy.context.object
    scene.camera.data.lens = 22
    point_at(scene.camera, (0, 1.63, -6.5))

    def light(position, target, power, size, color):
        bpy.ops.object.light_add(type="AREA", location=world_point(*position))
        obj = bpy.context.object
        obj.data.energy = power
        obj.data.shape = "DISK"
        obj.data.size = size
        obj.data.color = color
        point_at(obj, target)

    for z in (5.2, 1.8, -2.1, -5.6):
        light((0, 4.37, z), (0, 0.0, z), 330, 2.2, (0.68, 0.83, 1.0))
    light((4.75, 3.8, -3.9), (0, 1.4, -6.7), 175, 2.5, (1.0, 0.75, 0.5))
    light((-4.78, 2.2, 1.35), (-1.7, 1.1, 0.0), 120, 2.0, (0.56, 0.8, 1.0))
    bpy.ops.object.light_add(type="SUN", location=world_point(-0.52, 1.0, 0.45))
    sun = bpy.context.object
    sun.data.energy = 0.8
    sun.data.angle = 0.045
    sun.data.color = (1.0, 0.88, 0.70)
    point_at(sun, (0, 0, 0))

    scene.world = bpy.data.worlds.new("Vault ambient")
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.18, 0.25, 0.32, 1)
    scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.31
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 12
    scene.cycles.use_denoising = True
    scene.render.resolution_x = 960
    scene.render.resolution_y = 540
    scene.render.resolution_percentage = 100
    scene.render.filepath = str(OUTPUT / "blender-preview.png")
    bpy.ops.render.render(write_still=True)


def environment():
    """Write a smooth, low-resolution HDR sky with three broad, soft emitters."""
    width, height = 128, 64
    emitters = (
        ((-0.38, 0.79, 0.48), (2.05, 2.60, 3.64), 16.0),
        ((0.71, 0.65, -0.26), (1.36, 0.96, 0.63), 19.0),
        ((0.24, 0.35, -0.91), (0.64, 0.94, 1.31), 11.0),
    )
    pixels = bytearray()
    for row in range(height):
        theta = math.pi * (row + 0.5) / height
        y = math.cos(theta)
        for column in range(width):
            phi = math.tau * (column + 0.5) / width
            direction = (math.sin(theta) * math.cos(phi), y, math.sin(theta) * math.sin(phi))
            color = [0.062 + max(y, 0) * 0.10, 0.088 + max(y, 0) * 0.13, 0.13 + max(y, 0) * 0.17]
            for axis, spectrum, focus in emitters:
                weight = math.exp(focus * (sum(a * b for a, b in zip(direction, axis)) - 1))
                color = [base + weight * source for base, source in zip(color, spectrum)]
            fraction, exponent = math.frexp(max(color))
            scale = fraction * 256 / max(color)
            pixels.extend([min(255, int(channel * scale)) for channel in color] + [exponent + 128])
    header = f"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n"
    (OUTPUT / "vault.hdr").write_bytes(header.encode("ascii") + pixels)


if __name__ == "__main__":
    OUTPUT.mkdir(parents=True, exist_ok=True)
    room()
    prism()
    gate()
    environment()
