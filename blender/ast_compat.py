"""Pure-stdlib AST syntax checker, static safety scanner, and Blender 4.3+/5.2
compatibility rewriter for Flinch.

No third-party imports allowed (runs inside Blender's bundled Python).
"""

from __future__ import annotations

import ast
import os
from dataclasses import asdict, dataclass
from typing import List, Optional, Tuple


@dataclass
class AstRewrite:
    line: int
    rule_id: str
    before: str
    after: str
    reason: str


@dataclass
class StaticWarning:
    line: int
    code: str
    message: str


@dataclass
class AstAnalysisResult:
    ok: bool
    syntax_error: Optional[dict]
    rewritten_source: str
    rewrites: List[AstRewrite]
    warnings: List[StaticWarning]

    def to_dict(self) -> dict:
        return {
            "ok": self.ok,
            "syntax_error": self.syntax_error,
            "rewrites": [asdict(r) for r in self.rewrites],
            "warnings": [asdict(w) for w in self.warnings],
        }


# Principled BSDF socket renames introduced in Blender 4.0+ (still commonly hallucinated by LLMs)
PRINCIPLED_SOCKET_RENAMES = {
    "Specular": "Specular IOR Level",
    "Transmission": "Transmission Weight",
    "Coat": "Coat Weight",
    "Sheen": "Sheen Weight",
    "Emission": "Emission Color",
    "Subsurface": "Subsurface Weight",
}

DANGEROUS_MODULES = {"subprocess", "socket", "ctypes", "http", "urllib", "ftplib"}


class _SafetyVisitor(ast.NodeVisitor):
    def __init__(self, work_dir: Optional[str] = None) -> None:
        self.work_dir = os.path.abspath(work_dir) if work_dir else None
        self.warnings: List[StaticWarning] = []

    def visit_Import(self, node: ast.Import) -> None:
        for alias in node.names:
            root = alias.name.split(".")[0]
            if root in DANGEROUS_MODULES:
                self.warnings.append(
                    StaticWarning(
                        line=node.lineno,
                        code="UNTRUSTED_IMPORT",
                        message=f"Script imports '{alias.name}' (network/process module).",
                    )
                )
        self.generic_visit(node)

    def visit_ImportFrom(self, node: ast.ImportFrom) -> None:
        if node.module:
            root = node.module.split(".")[0]
            if root in DANGEROUS_MODULES:
                self.warnings.append(
                    StaticWarning(
                        line=node.lineno,
                        code="UNTRUSTED_IMPORT",
                        message=f"Script imports from '{node.module}' (network/process module).",
                    )
                )
        self.generic_visit(node)

    def visit_Call(self, node: ast.Call) -> None:
        full_name = _dotted_name(node.func)
        if full_name in {"os.system", "os.popen", "shutil.rmtree", "eval", "exec"}:
            self.warnings.append(
                StaticWarning(
                    line=node.lineno,
                    code="DANGEROUS_CALL",
                    message=f"Potentially unsafe call '{full_name}()' detected.",
                )
            )
        elif full_name == "open" and node.args and isinstance(node.args[0], ast.Constant):
            val = node.args[0].value
            if isinstance(val, str) and (os.path.isabs(val) or ".." in val):
                self.warnings.append(
                    StaticWarning(
                        line=node.lineno,
                        code="OUTSIDE_WORKDIR_PATH",
                        message=f"open() targets path outside working directory: {val!r}",
                    )
                )
        self.generic_visit(node)


class _BlenderCompatRewriter(ast.NodeTransformer):
    """Applies deterministic, auditable AST fixes for Blender 4.3+/5.2 drift."""

    def __init__(self) -> None:
        self.rewrites: List[AstRewrite] = []

    def visit_Attribute(self, node: ast.Attribute) -> ast.AST:
        self.generic_visit(node)
        # bpy.data.grease_pencils -> bpy.data.grease_pencils_v3 (Blender 4.3+ GPv3)
        if node.attr == "grease_pencils" and _dotted_name(node.value) == "bpy.data":
            self.rewrites.append(
                AstRewrite(
                    line=getattr(node, "lineno", 0),
                    rule_id="GPV3_DATA_COLLECTION",
                    before="bpy.data.grease_pencils",
                    after="bpy.data.grease_pencils_v3",
                    reason="Blender 4.3+/5.2 Grease Pencil v3 uses bpy.data.grease_pencils_v3.",
                )
            )
            node.attr = "grease_pencils_v3"
        return node

    def visit_Subscript(self, node: ast.Subscript) -> ast.AST:
        self.generic_visit(node)
        # bsdf.inputs["Specular"] -> bsdf.inputs["Specular IOR Level"]
        if (
            isinstance(node.value, ast.Attribute)
            and node.value.attr == "inputs"
            and isinstance(node.slice, ast.Constant)
            and isinstance(node.slice.value, str)
            and node.slice.value in PRINCIPLED_SOCKET_RENAMES
        ):
            old_key = node.slice.value
            new_key = PRINCIPLED_SOCKET_RENAMES[old_key]
            self.rewrites.append(
                AstRewrite(
                    line=getattr(node, "lineno", 0),
                    rule_id="PRINCIPLED_BSDF_SOCKET",
                    before=f'inputs["{old_key}"]',
                    after=f'inputs["{new_key}"]',
                    reason="Principled BSDF socket renamed in Blender 4.0+.",
                )
            )
            node.slice.value = new_key
        return node


def _dotted_name(node: ast.AST) -> str:
    parts: List[str] = []
    cur = node
    while isinstance(cur, ast.Attribute):
        parts.append(cur.attr)
        cur = cur.value
    if isinstance(cur, ast.Name):
        parts.append(cur.id)
    parts.reverse()
    return ".".join(parts)


def analyze_and_rewrite(
    source: str,
    work_dir: Optional[str] = None,
    enable_rewrites: bool = True,
) -> AstAnalysisResult:
    """Parse, statically scan, and optionally apply Blender 4.3+/5.2 AST rewrites."""
    try:
        tree = ast.parse(source)
    except SyntaxError as exc:
        return AstAnalysisResult(
            ok=False,
            syntax_error={
                "type": "SyntaxError",
                "message": exc.msg or str(exc),
                "line": exc.lineno,
                "col": exc.offset,
                "traceback": f"SyntaxError: {exc.msg} (line {exc.lineno}, col {exc.offset})",
            },
            rewritten_source=source,
            rewrites=[],
            warnings=[],
        )

    safety = _SafetyVisitor(work_dir=work_dir)
    safety.visit(tree)

    rewrites: List[AstRewrite] = []
    rewritten_source = source
    if enable_rewrites:
        rewriter = _BlenderCompatRewriter()
        tree = rewriter.visit(tree)
        ast.fix_missing_locations(tree)
        rewrites = rewriter.rewrites
        if rewrites:
            rewritten_source = ast.unparse(tree)

    return AstAnalysisResult(
        ok=True,
        syntax_error=None,
        rewritten_source=rewritten_source,
        rewrites=rewrites,
        warnings=safety.warnings,
    )
