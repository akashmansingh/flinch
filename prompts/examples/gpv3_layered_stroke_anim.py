"""Canonical Grease Pencil v3 (Blender 4.3+/5.2) example for Flinch few-shot prompts.

Demonstrates:
- Clean scene reset using bpy.data (avoiding fragile bpy.ops context polls)
- Grease Pencil v3 object creation (type == 'GREASEPENCIL')
- Hierarchical layers (Background + HeroArc)
- Multi-frame animated stroke drawing with per-point position, radius, and opacity
"""

import math
import bpy


def clear_scene() -> None:
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    for block in (bpy.data.meshes, bpy.data.materials, bpy.data.cameras, bpy.data.lights):
        for item in list(block):
            block.remove(item)
    if hasattr(bpy.data, "grease_pencils_v3"):
        for gp in list(bpy.data.grease_pencils_v3):
            bpy.data.grease_pencils_v3.remove(gp)


def make_gp_material(name: str, rgba: tuple[float, float, float, float]) -> bpy.types.Material:
    mat = bpy.data.materials.new(name=name)
    bpy.data.materials.create_gpencil_data(mat)
    mat.grease_pencil.show_stroke = True
    mat.grease_pencil.color = rgba
    mat.grease_pencil.show_fill = False
    return mat


def draw_arc_stroke(drawing, num_points: int, radius: float, phase: float, mat_index: int) -> None:
    drawing.add_strokes([num_points])
    stroke = drawing.strokes[-1]
    stroke.material_index = mat_index
    for i, pt in enumerate(stroke.points):
        t = i / max(1, num_points - 1)
        angle = phase + t * math.pi * 1.25
        pt.position = (math.cos(angle) * radius, 0.0, math.sin(angle) * radius + 1.5)
        pt.radius = 0.03 + 0.02 * math.sin(t * math.pi)
        pt.opacity = 1.0


def main() -> None:
    clear_scene()
    scene = bpy.context.scene
    scene.frame_start = 1
    scene.frame_end = 48
    scene.render.fps = 24

    gp_data = bpy.data.grease_pencils_v3.new("HeroGPv3")
    gp_obj = bpy.data.objects.new("HeroGPv3", gp_data)
    scene.collection.objects.link(gp_obj)

    mat_cyan = make_gp_material("CyanInk", (0.1, 0.85, 0.9, 1.0))
    mat_coral = make_gp_material("CoralInk", (0.95, 0.35, 0.25, 1.0))
    gp_data.materials.append(mat_cyan)
    gp_data.materials.append(mat_coral)

    # Layer hierarchy: static guide layer + animated hero stroke layer
    bg_layer = gp_data.layers.new("GuideRing")
    bg_frame = bg_layer.frames.new(1)
    draw_arc_stroke(bg_frame.drawing, num_points=32, radius=1.2, phase=0.0, mat_index=0)

    hero_layer = gp_data.layers.new("AnimatedArc")
    for frame_num in range(1, 49, 4):
        frame = hero_layer.frames.new(frame_num)
        phase = (frame_num / 48.0) * math.tau
        draw_arc_stroke(frame.drawing, num_points=24, radius=1.5, phase=phase, mat_index=1)

    # Frame camera squarely onto XZ drawing plane
    cam_data = bpy.data.cameras.new("GP_Camera")
    cam_obj = bpy.data.objects.new("GP_Camera", cam_data)
    scene.collection.objects.link(cam_obj)
    cam_obj.location = (0.0, -6.5, 1.5)
    cam_obj.rotation_euler = (math.radians(90.0), 0.0, 0.0)
    scene.camera = cam_obj


if __name__ == "__main__":
    main()
