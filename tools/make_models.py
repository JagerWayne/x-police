# Builds the five hero GLBs. Run: blender -b -P tools/make_models.py
# Preview the cockpit eye view instead: blender -b -P tools/make_models.py -- --preview
# Blender +Y is the nose; the glTF exporter turns it into Bevy's -Z forward.
import math
import os
import sys

import bpy
from mathutils import Matrix, Vector

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "models")
PREVIEW = "--preview" in sys.argv
MATS = {}


def mat(name, color, metal=0.8, rough=0.35, emit=None, strength=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*color, 1)
    b.inputs["Metallic"].default_value = metal
    b.inputs["Roughness"].default_value = rough
    if emit:
        b.inputs["Emission Color"].default_value = (*emit, 1)
        b.inputs["Emission Strength"].default_value = strength
    MATS[name] = m


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    MATS.clear()
    mat("hull", (0.035, 0.045, 0.065), 0.85, 0.32)
    mat("trim", (0.12, 0.13, 0.15), 0.9, 0.45)
    for name, c in (("led_green", (0.05, 1.0, 0.3)), ("led_blue", (0.1, 0.5, 1.0)), ("led_amber", (1.0, 0.45, 0.05))):
        mat(name, (0.02, 0.02, 0.02), 0.2, 0.5, c, 1.2)
    mat("strut", (0.006, 0.007, 0.009), 0.25, 0.65)  # dark gunmetal canopy frame
    mat("dark", (0.008, 0.008, 0.01), 0.5, 0.6)
    mat("canopy", (0.02, 0.08, 0.1), 0.9, 0.08)
    mat("police_blue", (0.02, 0.07, 0.24), 0.6, 0.3)
    mat("police_white", (0.82, 0.84, 0.86), 0.2, 0.3)
    mat("thruster_blue", (0.02, 0.1, 0.3), 0, 0.4, (0.1, 0.45, 1.0), 9)
    mat("nav_red", (0.2, 0, 0), 0, 0.4, (1.0, 0.02, 0.01), 8)
    mat("nav_green", (0, 0.2, 0.03), 0, 0.4, (0.02, 1.0, 0.15), 8)
    mat("strobe_red", (0.2, 0, 0), 0, 0.3, (1.0, 0.02, 0.02), 10)
    mat("strobe_blue", (0, 0, 0.2), 0, 0.3, (0.03, 0.15, 1.0), 10)
    mat("tail_red", (0.25, 0, 0), 0, 0.3, (1.0, 0.03, 0.02), 8)
    mat("eye_red", (0.3, 0, 0), 0, 0.2, (1.0, 0.0, 0.0), 14)
    mat("exhaust_orange", (0.3, 0.08, 0), 0, 0.4, (1.0, 0.28, 0.01), 9)
    mat("hazard_yellow", (0.75, 0.48, 0.01), 0.3, 0.55)
    mat("headlight", (0.8, 0.8, 0.7), 0, 0.2, (1.0, 0.9, 0.65), 12)
    mat("screen", (0.005, 0.01, 0.012), 0.0, 0.25, (0.02, 0.1, 0.09), 4)


def finish(obj, material):
    obj.data.materials.clear()
    obj.data.materials.append(MATS[material])
    return obj


def mesh(name, verts, faces, material):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.update()
    obj = bpy.data.objects.new(name, me)
    bpy.context.collection.objects.link(obj)
    return finish(obj, material)


def box(size, at, material, rot=(0, 0, 0), bevel=0.0, taper=1.0):
    """taper shrinks the +Y end, which gives wedge noses."""
    hx, hy, hz = (s / 2 for s in size)
    verts = []
    for y in (-hy, hy):
        k = taper if y > 0 else 1.0
        verts += [(-hx * k, y, -hz * k), (hx * k, y, -hz * k), (hx * k, y, hz * k), (-hx * k, y, hz * k)]
    faces = [(0, 1, 2, 3), (5, 4, 7, 6), (4, 0, 3, 7), (1, 5, 6, 2), (3, 2, 6, 7), (4, 5, 1, 0)]
    obj = mesh("box", verts, faces, material)
    obj.location = at
    obj.rotation_euler = rot
    if bevel:
        mod = obj.modifiers.new("bevel", "BEVEL")
        mod.width = bevel
        mod.segments = 1
    return obj


def cyl(radius, depth, at, material, axis="Y", sides=16, radius2=None):
    rot = {"X": (0, math.pi / 2, 0), "Y": (-math.pi / 2, 0, 0), "Z": (0, 0, 0)}[axis]
    bpy.ops.mesh.primitive_cone_add(
        vertices=sides, radius1=radius, radius2=radius if radius2 is None else radius2,
        depth=depth, location=at, rotation=rot)
    return finish(bpy.context.object, material)


def ring(radius, thick, at, material, axis="Y"):
    rot = {"X": (0, math.pi / 2, 0), "Y": (math.pi / 2, 0, 0), "Z": (0, 0, 0)}[axis]
    bpy.ops.mesh.primitive_torus_add(
        major_radius=radius, minor_radius=thick, major_segments=20, minor_segments=6,
        location=at, rotation=rot)
    return finish(bpy.context.object, material)


def rod(a, b, radius, material, sides=8):
    a, b = Vector(a), Vector(b)
    bpy.ops.mesh.primitive_cylinder_add(vertices=sides, radius=radius, depth=(b - a).length, location=(a + b) / 2)
    obj = bpy.context.object
    obj.rotation_euler = (b - a).to_track_quat("Z", "Y").to_euler()
    return finish(obj, material)


def export(name):
    if PREVIEW:
        return  # preview mode only renders; never overwrite the shipped GLB
    dg = bpy.context.evaluated_depsgraph_get()
    for obj in list(bpy.context.scene.objects):
        if obj.modifiers:
            obj.data = bpy.data.meshes.new_from_object(obj.evaluated_get(dg))
            obj.modifiers.clear()
    # One object per material keeps draw calls low and gives Bevy stable names.
    groups = {}
    for obj in bpy.context.scene.objects:
        if obj.type == "MESH":
            groups.setdefault((obj.get("pod", ""), obj.data.materials[0].name), []).append(obj)
    pivots = {}
    for (pod, key), objs in groups.items():
        bpy.ops.object.select_all(action="DESELECT")
        for o in objs:
            o.select_set(True)
        bpy.context.view_layer.objects.active = objs[0]
        if len(objs) > 1:
            bpy.ops.object.join()
        joined = bpy.context.view_layer.objects.active
        joined.name = f"{pod}_{key}" if pod else key
        if pod:
            # A named pivot at the nacelle centre lets the game swivel it.
            if pod not in pivots:
                pivot = bpy.data.objects.new(pod, None)
                bpy.context.collection.objects.link(pivot)
                pivot.location = ((-2.75 if pod == "pod_l" else 2.75), -0.05, -0.05)
                pivots[pod] = pivot
            bpy.context.view_layer.update()
            world = joined.matrix_world.copy()
            joined.parent = pivots[pod]
            joined.matrix_parent_inverse = Matrix()
            joined.matrix_world = world
    path = os.path.join(OUT, name + ".glb")
    bpy.ops.export_scene.gltf(filepath=path, export_format="GLB", export_apply=True)
    assert os.path.getsize(path) > 1000, path


def gunship():
    """Sleek interceptor: long low nose, faired canopy, swept short wings, compact pods."""
    reset()
    import bmesh

    def slab(pts, z0, z1, material):
        """Extrudes a flat polygon between two heights; winding is fixed afterwards."""
        n = len(pts)
        verts = [(x, y, z0) for x, y in pts] + [(x, y, z1) for x, y in pts]
        faces = [tuple(range(n)), tuple(range(n, 2 * n))]
        faces += [(i, (i + 1) % n, n + (i + 1) % n, n + i) for i in range(n)]
        obj = mesh("slab", verts, faces, material)
        bm = bmesh.new()
        bm.from_mesh(obj.data)
        bmesh.ops.recalc_face_normals(bm, faces=bm.faces[:])
        bm.to_mesh(obj.data)
        bm.free()
        return obj

    # Fuselage: low body, pointed nose, slimmer tail.
    box((1.5, 4.6, 0.6), (0, -0.6, 0), "hull", bevel=0.14)
    box((1.45, 2.6, 0.5), (0, 2.9, -0.02), "hull", bevel=0.1, taper=0.2)
    box((1.0, 1.3, 0.46), (0, -3.45, 0.0), "hull", bevel=0.1)
    box((0.2, 0.06, 0.06), (0, 4.2, -0.02), "headlight")
    box((0.8, 0.06, 0.08), (0, -4.12, 0.1), "tail_red")

    # Faired canopy with a dark rear frame and a police light bar on the spine.
    box((0.95, 1.9, 0.42), (0, 1.1, 0.42), "canopy", bevel=0.2, taper=0.45)
    box((0.75, 1.3, 0.2), (0, -0.5, 0.42), "trim", bevel=0.07)
    box((0.36, 0.2, 0.12), (-0.22, -1.25, 0.58), "strobe_red", bevel=0.04)
    box((0.36, 0.2, 0.12), (0.22, -1.25, 0.58), "strobe_blue", bevel=0.04)

    for s in (-1, 1):
        # Police livery: white flanks with a blue pinstripe.
        box((0.03, 2.6, 0.26), (s * 0.76, -0.9, 0.0), "police_white", bevel=0.02)
        box((0.02, 2.6, 0.05), (s * 0.79, -0.9, -0.02), "police_blue")
        # Aero fins, canted outward.
        box((0.05, 1.0, 0.6), (s * 0.5, -3.3, 0.6), "hull", bevel=0.03, rot=(0, s * 0.22, 0))
        # Swept short wing with a white stripe and a tip light.
        slab([(s * 0.7, 1.0), (s * 2.15, -0.1), (s * 2.15, -1.0), (s * 0.7, -1.6)], -0.1, 0.05, "hull")
        slab([(s * 0.9, 0.55), (s * 2.0, -0.3), (s * 2.0, -0.42), (s * 0.9, 0.0)], 0.05, 0.075, "police_white")
        box((0.08, 0.3, 0.08), (s * 2.15, -0.55, 0.0), "nav_red" if s < 0 else "nav_green")

        # Compact pod, pivot at (s*2.75, -0.05, -0.05). Nozzle is 0.90 behind the pivot.
        before = set(bpy.context.scene.objects)
        px = s * 2.75
        cyl(0.27, 1.8, (px, -0.05, -0.05), "hull", radius2=0.33, sides=20)
        ring(0.33, 0.04, (px, 0.84, -0.05), "trim")
        cyl(0.3, 0.08, (px, 0.82, -0.05), "dark", sides=20)
        ring(0.29, 0.05, (px, -0.93, -0.05), "dark")
        cyl(0.22, 0.1, (px, -0.94, -0.05), "thruster_blue", sides=20)
        box((0.08, 0.3, 0.08), (s * 3.14, -0.05, -0.05), "nav_red" if s < 0 else "nav_green")
        for part in set(bpy.context.scene.objects) - before:
            part["pod"] = "pod_l" if s < 0 else "pod_r"
        # Fixed shaft on the swivel axis: it joins the pod to the wing and never moves.
        rod((s * 2.1, -0.05, -0.05), (s * 2.5, -0.05, -0.05), 0.07, "trim")
    export("havr_x_gunship")


def screen_quad(center, w, h, pitch, yaw, quadrant):
    """A flat panel facing the pilot, UV-mapped to one quadrant of the HUD atlas."""
    rot = Matrix.Rotation(yaw, 3, "Z") @ Matrix.Rotation(pitch, 3, "X")
    c = Vector(center)
    corners = [(-w / 2, -h / 2), (w / 2, -h / 2), (w / 2, h / 2), (-w / 2, h / 2)]
    verts = [c + rot @ Vector((x, 0, z)) for x, z in corners]
    obj = mesh("screen", verts, [(0, 1, 2, 3)], "screen")
    u0, v0 = (quadrant % 2) * 0.5, 0.5 - (quadrant // 2) * 0.5  # Blender V is bottom-up
    uv = obj.data.uv_layers.new(name="UVMap")
    for i, (du, dv) in enumerate([(0, 0), (0.5, 0), (0.5, 0.5), (0, 0.5)]):
        uv.data[i].uv = (u0 + du, v0 + dv)


def cockpit():
    """Origin is the pilot's eye. Looks down +Y. The game shifts the cockpit down 0.07 m,
    so the frame's bottom edge at depth y is z_model - 0.07 >= -0.70*y for every screen."""
    reset()
    # Glare shield lip: its top edge sits near 72-75% down the frame.
    box((1.5, 0.3, 0.07), (0, 1.1, -0.35), "dark", bevel=0.03)
    # Dash body behind the panels (top z -0.38, so it stays in the bottom ~28%).
    box((1.5, 0.35, 0.9), (0, 1.425, -0.83), "hull", bevel=0.05)
    for x in (-0.74, -0.62, 0.62, 0.74):  # vent slots on the lip
        box((0.07, 0.03, 0.04), (x, 0.94, -0.33), "dark")
    for i, x in enumerate((-0.6, -0.5, 0.5, 0.6)):  # small lit buttons
        box((0.035, 0.02, 0.02), (x, 0.94, -0.36), ("led_green", "led_blue")[i % 2])

    # Four instrument panels: raised bezels, flat 16:9 screens. Centre pair sits a little higher.
    panels = ((-0.51, -0.46, 0), (-0.17, -0.44, 1), (0.17, -0.44, 2), (0.51, -0.46, 3))
    for x, z, q in panels:
        box((0.36, 0.35, 0.22), (x, 1.075, z), "trim", bevel=0.02)  # raised bezel
        screen_quad((x, 0.89, z), 0.32, 0.18, 0.0, 0.0, q)
        for dz in (-0.1, 0.1):  # bolts on the bezel face
            cyl(0.012, 0.02, (x - 0.175, 0.9, z + dz), "dark", sides=8)
            cyl(0.012, 0.02, (x + 0.175, 0.9, z + dz), "dark", sides=8)
    # Rail under the panels, with a dark grille behind it.
    box((1.5, 0.12, 0.05), (0, 1.1, -0.62), "dark")
    box((1.5, 0.04, 0.03), (0, 0.9, -0.62), "trim")
    for x in (-0.7, 0.7):
        box((0.06, 0.03, 0.03), (x, 1.2, -0.6), "led_blue" if x > 0 else "led_amber")

    # Keypad to the right of the right-hand panel, lit corner key.
    box((0.2, 0.1, 0.26), (0.82, 1.2, -0.62), "trim", bevel=0.02)
    for r in range(3):
        for c in range(3):
            key = "led_blue" if (r, c) == (0, 2) else "dark"
            cyl(0.02, 0.03, (0.75 + c * 0.07, 1.135, -0.56 - r * 0.07), key, sides=8)

    # Knobs and toggles on the lower console.
    for x, z in ((-0.78, -0.6), (-0.82, -0.72)):
        cyl(0.04, 0.05, (x, 1.23, z), "trim", sides=14)
        cyl(0.025, 0.02, (x, 1.2, z), "dark", sides=10)
    for x in (-0.6, -0.45, -0.3, 0.3, 0.45, 0.6):
        rod((x, 1.25, -0.66), (x, 1.2, -0.61), 0.008, "trim")
        box((0.03, 0.03, 0.03), (x, 1.19, -0.6), "led_blue" if x > 0 else "led_amber")

    for s in (-1, 1):
        # Canopy strut: foot on the dash, diverging up to the top frame.
        base, mid, top = (s * 0.22, 1.25, -0.32), (s * 0.3, 1.15, 0.2), (s * 0.52, 1.05, 0.8)
        box((0.2, 0.2, 0.18), (s * 0.22, 1.3, -0.3), "strut", bevel=0.03)
        rod(base, mid, 0.045, "strut", sides=12)
        rod(mid, top, 0.04, "strut", sides=12)
        # Side-window sill out to the screen edge, and the frame down to the corner.
        corner = (s * 0.74, 1.08, -0.34)
        rod(base, corner, 0.035, "strut")
        rod(corner, (s * 1.5, 1.0, -0.22), 0.04, "strut")
        rod(corner, (s * 1.25, 0.95, -0.75), 0.05, "strut")

    # Top frame arching across the canopy.
    arc = [(-0.52, 1.05, 0.8), (-0.26, 1.0, 0.86), (0, 0.98, 0.88), (0.26, 1.0, 0.86), (0.52, 1.05, 0.8)]
    for a, b in zip(arc, arc[1:]):
        rod(a, b, 0.035, "strut", sides=12)
    export("cockpit")


def spinner():
    reset()
    # Dark blue body with white doors and roof, light bar, headlights, red tail lights.
    box((2.1, 3.0, 0.55), (0, -0.3, 0), "police_blue", bevel=0.12)
    box((2.0, 1.7, 0.5), (0, 1.9, -0.05), "police_blue", bevel=0.06, taper=0.35)
    box((1.5, 1.6, 0.52), (0, -0.25, 0.48), "canopy", bevel=0.2, taper=0.6)
    box((1.4, 1.2, 0.07), (0, -0.3, 0.8), "police_white", bevel=0.03)  # white roof
    box((1.3, 0.3, 0.1), (0, -0.5, 0.9), "dark")
    box((0.55, 0.26, 0.16), (-0.32, -0.5, 1.0), "strobe_red", bevel=0.04)
    box((0.55, 0.26, 0.16), (0.32, -0.5, 1.0), "strobe_blue", bevel=0.04)
    for s in (-1, 1):
        box((0.06, 1.5, 0.42), (s * 1.06, -0.25, 0.02), "police_white", bevel=0.02)  # door
        box((0.07, 1.5, 0.05), (s * 1.07, -0.25, 0.2), "dark")  # door seam
        for y in (1.0, -1.25):
            cyl(0.4, 0.22, (s * 1.05, y, -0.18), "dark", axis="X", sides=12)
        cyl(0.22, 0.3, (s * 0.55, -1.9, 0.02), "trim", sides=10)
        cyl(0.16, 0.06, (s * 0.55, -2.07, 0.02), "thruster_blue", sides=10)
        box((0.35, 0.08, 0.1), (s * 0.45, 2.74, -0.08), "headlight")
        box((0.7, 0.06, 0.1), (s * 0.6, -1.81, 0.24), "tail_red", bevel=0.02)  # tail light
    export("police_spinner")


def drone():
    reset()
    box((1.0, 2.4, 0.6), (0, 0, 0), "hull", bevel=0.14, taper=0.45)
    box((0.7, 1.0, 0.75), (0, -0.7, 0.05), "trim", bevel=0.12)
    cyl(0.24, 0.2, (0, 1.22, 0.02), "dark", sides=14)
    cyl(0.16, 0.08, (0, 1.35, 0.02), "eye_red", sides=14)
    # Body greebles: vent slots, a dorsal fin and deck panels.
    box((0.4, 0.3, 0.06), (0, 0.5, 0.33), "trim", bevel=0.02)
    box((0.2, 0.2, 0.1), (0.2, 0.2, 0.36), "dark")
    for k in range(4):
        box((0.04, 0.4, 0.04), (0.0, -0.5 + k * 0.18, 0.33), "dark")
    for s in (-1, 1):
        # Swept-forward wing: tips sit ahead of the root.
        pts = [(s * 0.45, -0.1), (s * 2.5, 0.75), (s * 2.5, 1.25), (s * 0.45, -1.0)]
        verts = [(x, y, z) for z in (-0.06, 0.06) for x, y in pts]
        faces = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)]
        if s < 0:
            faces = [f[::-1] for f in faces]
        mesh("wing", verts, faces, "hull")
        box((0.9, 0.4, 0.02), (s * 1.2, 0.2, 0.08), "trim", rot=(0, 0, s * 0.3))  # wing panel
        for k in range(3):
            box((0.05, 0.5, 0.02), (s * (1.6 + k * 0.25), 0.4, 0.09), "dark")  # panel lines
        box((0.34, 1.1, 0.34), (s * 2.55, 1.05, 0), "trim", bevel=0.08)
        for dx in (-0.08, 0.08):
            for dz in (-0.08, 0.08):
                cyl(0.055, 0.06, (s * 2.55 + dx, 1.62, dz), "exhaust_orange", sides=8)
        cyl(0.24, 0.6, (s * 0.38, -1.35, 0), "dark", sides=10)
        cyl(0.17, 0.08, (s * 0.38, -1.68, 0), "exhaust_orange", sides=10)
        cyl(0.16, 0.25, (s * 0.9, -0.2, -0.25), "dark", axis="Y", sides=12)  # side intake
        ring(0.17, 0.03, (s * 0.9, -0.33, -0.25), "trim")
        box((0.06, 0.7, 0.55), (s * 0.45, -0.95, 0.5), "trim", rot=(0, s * 0.5, 0), bevel=0.02)
    export("raider_drone")


def carrier():
    reset()
    box((3.2, 9.0, 0.6), (0, -0.4, -0.7), "dark", bevel=0.1)
    box((3.0, 2.2, 2.2), (0, 4.2, 0.2), "hull", bevel=0.35, taper=0.75)
    box((2.4, 0.1, 0.7), (0, 5.3, 0.55), "canopy")
    # Deck greebles: antenna mast, hull seams and roof vents.
    rod((0, 3.0, 1.3), (0, 3.0, 2.2), 0.04, "trim")
    for y in (-0.5, -2.5, -4.5):
        box((1.6, 0.12, 0.05), (0, y, -1.03), "dark")
    for y, m in ((1.6, "trim"), (-1.2, "hull"), (-4.0, "trim")):
        box((3.4, 2.6, 2.4), (0, y, 0.85), m, bevel=0.12)
        for s in (-1, 1):
            for k in range(3):
                box((0.06, 0.34, 2.3), (s * 1.73, y - 0.7 + k * 0.7, 0.85), "hazard_yellow", rot=(0.55, 0, 0))
            for k in range(3):
                box((0.04, 0.5, 0.25), (s * 1.72, y - 0.5 + k * 0.5, 1.9), "dark")  # roof vents
            cyl(0.3, 0.3, (s * 1.0, y + 1.0, 0.6), "dark", axis="Y", sides=12)  # intake
    for s in (-1, 1):
        box((0.5, 0.12, 0.3), (s * 0.9, 5.33, -0.35), "headlight")
        box((0.2, 9.0, 0.2), (s * 1.6, -0.4, -0.45), "hazard_yellow")
        for y in (3.0, -0.4, -3.8):
            ring(0.6, 0.14, (s * 1.0, y, -1.2), "trim", axis="Z")
            ring(0.42, 0.05, (s * 1.0, y, -1.32), "thruster_blue", axis="Z")
        box((0.4, 0.1, 0.2), (s * 1.1, -5.0, -0.6), "nav_red")
        box((0.08, 1.6, 0.1), (s * 1.62, 2.0, -0.4), "nav_green")  # side running light
    export("cargo_carrier")


def preview():
    """Renders the cockpit from the eye (72 deg vertical, 16:9) to target/preview/cockpit.png."""
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 64
    scene.render.resolution_x, scene.render.resolution_y = 1280, 720
    scene.render.resolution_percentage = 100
    cam_data = bpy.data.cameras.new("eye")
    cam_data.lens_unit = "FOV"
    cam_data.sensor_fit = "VERTICAL"
    cam_data.angle_y = math.radians(72)
    cam = bpy.data.objects.new("eye", cam_data)
    cam.location = (0, 0, 0.07)  # equals the game shifting the cockpit down 0.07 m
    cam.rotation_euler = (math.pi / 2, 0, 0)  # -Z to +Y, Z stays up
    bpy.context.collection.objects.link(cam)
    scene.camera = cam
    world = bpy.data.worlds.new("preview")
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs[0].default_value = (0.05, 0.06, 0.08, 1)
    scene.world = world
    for name, kind, energy, loc, rot in (
        ("sun", "SUN", 3.0, (0, 0, 0), (0.7, 0.2, 0.9)),
        ("top", "AREA", 300.0, (0, 1.0, 2.0), (0, 0, 0)),
    ):
        ld = bpy.data.lights.new(name, kind)
        ld.energy = energy
        if kind == "AREA":
            ld.size = 3.0
        lo = bpy.data.objects.new(name, ld)
        lo.location, lo.rotation_euler = loc, rot
        bpy.context.collection.objects.link(lo)
    path = os.path.abspath(os.path.join(OUT, "..", "..", "target", "preview", "cockpit.png"))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    print("PREVIEW", path)


os.makedirs(OUT, exist_ok=True)
if PREVIEW:
    cockpit()
    preview()
else:
    for build in (gunship, cockpit, spinner, drone, carrier):
        build()
    print("MODELS OK")
