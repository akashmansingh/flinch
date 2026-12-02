"""Multi-engine headless render controller & viewport scrubber exporter for Flinch.

Supports Workbench (default headless-safe), EEVEE (BLENDER_EEVEE_NEXT / BLENDER_EEVEE),
and Cycles (with CPU fallback) plus evenly spaced frame sampling for UI scrubbing.
"""

from __future__ import annotations

import os
from typing import Dict, List, Optional

import bpy


SUPPORTED_ENGINES = {
    "WORKBENCH": "BLENDER_WORKBENCH",
    "EEVEE": "BLENDER_EEVEE_NEXT",
    "CYCLES": "CYCLES",
}


def resolve_engine(requested: str) -> str:
    key = requested.strip().upper()
    if key == "EEVEE":
        # Blender 4.2+ uses BLENDER_EEVEE_NEXT; fall back cleanly if unavailable.
        enum_ids = {
            item.identifier
            for item in bpy.types.RenderSettings.bl_rna.properties["engine"].enum_items
        }
        if "BLENDER_EEVEE_NEXT" in enum_ids:
            return "BLENDER_EEVEE_NEXT"
        if "BLENDER_EEVEE" in enum_ids:
            return "BLENDER_EEVEE"
        return "BLENDER_WORKBENCH"
    return SUPPORTED_ENGINES.get(key, "BLENDER_WORKBENCH")


def ensure_camera(scene: bpy.types.Scene) -> None:
    if scene.camera is not None:
        return
    cam_data = bpy.data.cameras.new("FlinchAutoCamera")
    cam_obj = bpy.data.objects.new("FlinchAutoCamera", cam_data)
    scene.collection.objects.link(cam_obj)
    cam_obj.location = (6.0, -6.0, 4.5)
    direction = (-cam_obj.location).normalized()
    cam_obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    scene.camera = cam_obj


def configure_render_engine(
    scene: bpy.types.Scene,
    engine: str = "WORKBENCH",
    samples: int = 16,
    width: int = 640,
    height: int = 360,
) -> str:
    resolved = resolve_engine(engine)
    scene.render.engine = resolved
    scene.render.resolution_x = width
    scene.render.resolution_y = height
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"

    clamped_samples = max(1, min(int(samples), 256))

    if resolved == "CYCLES":
        scene.cycles.device = "CPU"
        scene.cycles.samples = clamped_samples
        scene.cycles.use_denoising = False
    elif resolved in {"BLENDER_EEVEE_NEXT", "BLENDER_EEVEE"}:
        if hasattr(scene.eevee, "taa_render_samples"):
            scene.eevee.taa_render_samples = clamped_samples
    elif resolved == "BLENDER_WORKBENCH":
        scene.display.shading.light = "STUDIO"
        scene.display.shading.color_type = "MATERIAL"

    return resolved


def select_scrub_frames(frame_start: int, frame_end: int, max_frames: int = 8) -> List[int]:
    if frame_end <= frame_start or max_frames <= 1:
        return [frame_start]
    total = frame_end - frame_start + 1
    if total <= max_frames:
        return list(range(frame_start, frame_end + 1))
    step = (frame_end - frame_start) / (max_frames - 1)
    return sorted({int(round(frame_start + i * step)) for i in range(max_frames)})


def render_preview_frames(
    out_dir: str,
    engine: str = "WORKBENCH",
    samples: int = 16,
    width: int = 640,
    height: int = 360,
    max_frames: int = 8,
) -> Dict[str, object]:
    """Render up to `max_frames` evenly spaced frames for desktop viewport scrubbing."""
    os.makedirs(out_dir, exist_ok=True)
    scene = bpy.context.scene
    ensure_camera(scene)
    resolved_engine = configure_render_engine(
        scene, engine=engine, samples=samples, width=width, height=height
    )

    frames_to_render = select_scrub_frames(scene.frame_start, scene.frame_end, max_frames)
    artifacts: List[Dict[str, object]] = []

    for frame in frames_to_render:
        scene.frame_set(frame)
        filepath = os.path.join(out_dir, f"frame_{frame:04d}.png")
        scene.render.filepath = filepath
        bpy.ops.render.render(write_still=True)

        nonblank = os.path.exists(filepath) and os.path.getsize(filepath) > 512
        artifacts.append(
            {
                "frame": frame,
                "path": filepath,
                "width": width,
                "height": height,
                "nonblank": nonblank,
            }
        )

    return {
        "engine": resolved_engine,
        "samples": samples,
        "frames": artifacts,
    }
