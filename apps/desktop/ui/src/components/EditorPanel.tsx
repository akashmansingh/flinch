import { useStore } from '../state/useStore';
import { Editor, DiffEditor, type Monaco } from '@monaco-editor/react';
import {
  WarningCircle as AlertCircle, CheckCircle as CheckCircle2, DownloadSimple as Download, FileCode,
  CaretDown as ChevronDown, CaretRight as ChevronRight, Copy, Code as Code2, Sparkle as Sparkles,
  Columns, Video, BookOpenText,
} from '@phosphor-icons/react';
import { invoke } from '@tauri-apps/api/core';
import { tempDir, join } from '@tauri-apps/api/path';
import { save } from '@tauri-apps/plugin-dialog';
import { cn } from '../lib/utils';
import { useState, useEffect, useRef, useMemo } from 'react';
import { FrameScrubber } from './FrameScrubber';
import { GuideDock } from './ModelingGuide';
import { resolveGuide } from '../lib/guide';

const DEFAULT_SCRIPT = ``;

export function EditorPanel() {
  const { attempts, activeAttemptIndex, setActiveAttempt, finalResult, theme, fontSize, guideOpen, setGuideOpen } = useStore();
  const [errorExpanded, setErrorExpanded] = useState(true);
  const [viewMode, setViewMode] = useState<'split' | 'viewport' | 'code'>('split');

  // Resizable split: top code %, bottom preview %
  const [splitPct, setSplitPct] = useState(55);
  const dragging = useRef(false);
  const containerRef = useRef<HTMLDivElement>(null);

  const handleEditorWillMount = (monaco: Monaco) => {
    monaco.editor.defineTheme('cursor-dark', {
      base: 'vs-dark',
      inherit: true,
      rules: [],
      colors: {
        'editor.background': '#09090b',
        'editor.lineHighlightBackground': '#141418',
        'editorLineNumber.foreground': '#40404a',
        'editorLineNumber.activeForeground': '#a1a1aa',
        'editorGutter.background': '#09090b',
        'editor.selectionBackground': '#1e3a5f',
        'editor.inactiveSelectionBackground': '#172538',
      },
    });
    // Pitch-black workbench theme for the code/AST views.
    monaco.editor.defineTheme('flinch-obsidian', {
      base: 'vs-dark',
      inherit: true,
      rules: [
        { token: 'comment', foreground: '525866', fontStyle: 'italic' },
        { token: 'keyword', foreground: '38BDF8' },
        { token: 'string', foreground: 'A7F3D0' },
        { token: 'number', foreground: 'FBBF24' },
        { token: 'type', foreground: 'C084FC' },
      ],
      colors: {
        'editor.background': '#000000',
        'editor.foreground': '#E5E7EB',
        'editorGutter.background': '#000000',
        'editorLineNumber.foreground': '#3F4451',
        'editorLineNumber.activeForeground': '#E5E7EB',
        'editor.lineHighlightBackground': '#0D1017',
        'editor.selectionBackground': '#1D2B3A',
        'diffEditor.insertedTextBackground': '#064E3B55',
        'diffEditor.removedTextBackground': '#7F1D1D55',
      },
    });
  };

  const [codeTheme, setCodeTheme] = useState<'cursor-dark' | 'flinch-obsidian'>('cursor-dark');
  const monacoTheme =
    theme === 'light' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: light)').matches)
      ? 'vs-light'
      : codeTheme;

  const currentAttempt  = attempts[activeAttemptIndex];
  const previousAttempt = activeAttemptIndex > 0 ? attempts[activeAttemptIndex - 1] : null;
  const script          = currentAttempt ? currentAttempt.script : DEFAULT_SCRIPT;
  // AST diff: raw extracted script vs what the compatibility rewriter actually ran.
  const extractedScript = currentAttempt?.extracted_script ?? null;
  const hasAstRewrite   = Boolean(extractedScript && extractedScript !== script);
  const [astDiff, setAstDiff] = useState(false);
  useEffect(() => { if (!hasAstRewrite) setAstDiff(false); }, [hasAstRewrite]);
  const rewrites        = currentAttempt?.harness_result?.rewrites ?? [];
  const diffOriginal    = astDiff ? (extractedScript ?? '') : (previousAttempt?.script ?? '');
  const isDiffMode      = astDiff
    ? hasAstRewrite
    : Boolean(previousAttempt && currentAttempt && currentAttempt.script !== previousAttempt.script);
  const hasError        = Boolean(currentAttempt?.harness_result && !currentAttempt.harness_result.ok);
  const isSuccess       = Boolean(currentAttempt?.harness_result?.ok);

  // Drag handler for resizing split
  const onMouseDown = () => { dragging.current = true; };
  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!dragging.current || !containerRef.current) return;
      const rect = containerRef.current.getBoundingClientRect();
      const pct = ((e.clientY - rect.top) / rect.height) * 100;
      setSplitPct(Math.min(Math.max(pct, 20), 80));
    };
    const onUp = () => { dragging.current = false; };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, []);

  const handleExportBlend = async () => {
    const path = await save({ filters: [{ name: 'Blender', extensions: ['blend'] }] });
    if (path) await invoke('export_blend', { script, outPath: path });
  };

  const handleSavePy = async () => {
    const path = await save({ filters: [{ name: 'Python', extensions: ['py'] }] });
    if (path) await invoke('export_script', { script, outPath: path });
  };

  const handleCopyCode = async () => {
    try { await navigator.clipboard.writeText(script); } catch (err) { console.error(err); }
  };

  const handleOpenExternal = async () => {
    try {
      const { openPath } = await import('@tauri-apps/plugin-opener');
      const tDir   = await tempDir();
      const rand   = Math.random().toString(36).substring(7);
      const outPath = await join(tDir, `flinch_script_${rand}.py`);
      await invoke('export_script', { script, outPath });
      await openPath(outPath);
    } catch (err) { console.error(err); }
  };

  const frameRange: [number, number] = useMemo(() => {
    return currentAttempt?.harness_result?.scene_stats
      ? [
          currentAttempt.harness_result.scene_stats.frame_range[0],
          currentAttempt.harness_result.scene_stats.frame_range[1],
        ]
      : [1, 60];
  }, [currentAttempt?.harness_result?.scene_stats?.frame_range]);

  // Guide for the attempt being viewed; "unchanged" replies fall back to the earlier guide.
  const guide = useMemo(
    () => resolveGuide(attempts.map((a) => a.raw_response), activeAttemptIndex),
    [attempts, activeAttemptIndex],
  );

  if (attempts.length === 0) {
    return (
      <div className="flex-1 flex flex-col h-full bg-flinch-deep items-center justify-center text-flinch-text-muted space-y-4">
        <Sparkles size={48} className="text-flinch-border-dim opacity-50" />
        <div className="text-lg font-medium text-flinch-text-dim">Start a New Session</div>
        <div className="text-sm">Enter a prompt in the chat panel to generate a 3D script.</div>
      </div>
    );
  }

  return (
    <div className="flex-1 flex flex-col min-w-0 bg-flinch-deep overflow-hidden">
      {/* ── Toolbar ─────────────────────────────────────────── */}
      <div className="flex items-center justify-between px-3 py-1.5 border-b border-flinch-border-dim bg-flinch-panel/80 flinch-glass shrink-0">
        {/* Attempt tabs or Workspace indicator */}
        <div className="flex items-center gap-2">
          {attempts.length === 0 ? (
            <div className="flex items-center gap-1.5 px-2.5 py-1 rounded text-xs font-medium text-flinch-text-dim bg-flinch-surface/40">
              <Sparkles size={12} className="text-flinch-accent" />
              <span>Workspace</span>
            </div>
          ) : (
            attempts.map((att, idx) => {
              const attError = att.harness_result && !att.harness_result.ok;
              const attOk    = att.harness_result?.ok;
              return (
                <button
                  key={idx}
                  onClick={() => setActiveAttempt(idx)}
                  className={cn(
                    "px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring",
                    "flex items-center gap-1.5",
                    activeAttemptIndex === idx
                      ? "bg-flinch-surface text-flinch-text shadow-flinch-panel"
                      : "text-flinch-text-muted hover:text-flinch-text-dim hover:bg-flinch-surface/40"
                  )}
                >
                  <span>Attempt {idx + 1}</span>
                  {attError ? (
                    <AlertCircle size={12} className="text-flinch-error" />
                  ) : attOk ? (
                    <CheckCircle2 size={12} className="text-flinch-success" />
                  ) : null}
                </button>
              );
            })
          )}

          {/* View mode toggle */}
          <div className="flex items-center gap-1 bg-flinch-surface/60 p-1 rounded-md border border-flinch-border-dim ml-2">
            <button
              onClick={() => setViewMode('split')}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition flex items-center gap-1.5",
                viewMode === 'split' ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text"
              )}
              title="Split View (Code + Viewport)"
            >
              <Columns size={16} /> <span>Split</span>
            </button>
            <button
              onClick={() => setViewMode('viewport')}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition flex items-center gap-1.5",
                viewMode === 'viewport' ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text"
              )}
              title="Full Viewport & Timeline Scrubber"
            >
              <Video size={16} /> <span>Viewport & Timeline</span>
            </button>
            <button
              onClick={() => setViewMode('code')}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition flex items-center gap-1.5",
                viewMode === 'code' ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text"
              )}
              title="Code Editor Only"
            >
              <Code2 size={16} /> <span>Code</span>
            </button>
          </div>

          {/* Diff mode: attempt-over-attempt or AST raw-vs-rewritten */}
          <div className="flex items-center gap-1 bg-flinch-surface/60 p-1 rounded-md border border-flinch-border-dim ml-2">
            <button
              onClick={() => setAstDiff(false)}
              disabled={!previousAttempt}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition flex items-center gap-1.5",
                !astDiff ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text",
                !previousAttempt && "opacity-40"
              )}
              title="Diff between attempts"
            >
              Attempt Δ
            </button>
            <button
              onClick={() => setAstDiff(true)}
              disabled={!hasAstRewrite}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition flex items-center gap-1.5",
                astDiff ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text",
                !hasAstRewrite && "opacity-40"
              )}
              title="Diff: raw extracted script vs AST-rewritten script that actually ran"
            >
              AST Δ{rewrites.length > 0 ? ` (${rewrites.length})` : ''}
            </button>
            <button
              onClick={() => setCodeTheme(codeTheme === 'flinch-obsidian' ? 'cursor-dark' : 'flinch-obsidian')}
              className={cn(
                "px-3 py-1.5 text-sm font-medium rounded flinch-transition",
                codeTheme === 'flinch-obsidian' ? "bg-flinch-accent text-white shadow-xs" : "text-flinch-text-muted hover:text-flinch-text"
              )}
              title="Toggle pitch-black editor theme"
            >
              ◐
            </button>
          </div>
        </div>

        {/* Status + Export actions */}
        <div className="flex items-center gap-3">
          {finalResult && (
            <div className={cn(
              "flinch-badge text-xs px-2.5 py-1",
              finalResult.success
                ? "text-flinch-success bg-flinch-success/10 border border-flinch-success/20"
                : "text-flinch-error bg-flinch-error/10 border border-flinch-error/20"
            )}>
              {finalResult.success ? <><CheckCircle2 size={14} /> Passed</> : <><AlertCircle size={14} /> Failed</>}
            </div>
          )}
          <div className="w-px h-5 bg-flinch-border-dim mx-1" />

          <button
            onClick={() => setGuideOpen(!guideOpen)}
            aria-pressed={guideOpen}
            title="Manual modeling guide: how to build this model by hand in Blender"
            className={cn(
              "flex items-center gap-2 px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring border",
              guideOpen
                ? "bg-flinch-accent text-white border-flinch-accent"
                : "text-flinch-text-dim hover:text-flinch-text bg-flinch-surface/40 hover:bg-flinch-surface border-flinch-border-dim"
            )}
          >
            <BookOpenText size={16} />
            <span>Guide</span>
            {guide && !guideOpen && <span className="w-1.5 h-1.5 rounded-full bg-flinch-accent" aria-label="Guide available" />}
          </button>
          <button onClick={handleCopyCode} title="Copy Code"
            className="flex items-center gap-2 px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring text-flinch-text-dim hover:text-flinch-text bg-flinch-surface/40 hover:bg-flinch-surface border border-flinch-border-dim">
            <Copy size={16} /> Copy Code
          </button>
          <button onClick={handleOpenExternal} title="Open in External Editor"
            className="flex items-center gap-2 px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring text-flinch-text-dim hover:text-flinch-text bg-flinch-surface/40 hover:bg-flinch-surface border border-flinch-border-dim">
            <Code2 size={16} />
          </button>
          <button onClick={handleExportBlend}
            className="flex items-center gap-2 px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring text-flinch-text-dim hover:text-flinch-text bg-flinch-surface/40 hover:bg-flinch-surface border border-flinch-border-dim">
            <Download size={16} /> .blend
          </button>
          <button onClick={handleSavePy}
            className="flex items-center gap-2 px-4 py-2 rounded-md text-sm font-medium flinch-transition flinch-focus-ring text-flinch-text-dim hover:text-flinch-text bg-flinch-surface/40 hover:bg-flinch-surface border border-flinch-border-dim">
            <FileCode size={16} /> .py
          </button>
        </div>
      </div>

      {/* ── Main Workspace Area (+ docked modeling guide) ─── */}
      <div className="flex flex-1 min-h-0 min-w-0">
      <div ref={containerRef} className="flex-1 min-w-0 flex flex-col min-h-0 overflow-hidden">
        {viewMode === 'viewport' ? (
          /* FULL VIEWPORT & SCRUBBER */
          <div className="flex-1 min-h-0 overflow-hidden flex flex-col">
            <FrameScrubber script={script} frameRange={frameRange} />
          </div>
        ) : viewMode === 'code' ? (
          /* FULL CODE */
          <div className="flex-1 min-h-0 overflow-hidden flex flex-col">
            <div className="px-3 py-1 bg-flinch-panel/40 border-b border-flinch-border-dim/40 text-2xs font-mono text-flinch-text-muted flex items-center justify-between shrink-0">
              <span>Python (bpy)</span>
              <span>{currentAttempt ? `Attempt ${activeAttemptIndex + 1}` : 'Live Editor'}</span>
            </div>
            <div className="flex-1 min-h-0">
              {isDiffMode && (astDiff ? hasAstRewrite : previousAttempt) ? (
                <DiffEditor
                  language="python" theme={monacoTheme}
                  beforeMount={handleEditorWillMount}
                  original={diffOriginal}
                  modified={script}
                  options={{
                    readOnly: false, minimap: { enabled: false }, scrollBeyondLastLine: false,
                    renderSideBySide: false, fontSize, lineHeight: Math.round(fontSize * 1.5),
                    fontFamily: "'JetBrains Mono','Fira Code','Cascadia Code',monospace",
                    padding: { top: 10, bottom: 10 }, smoothScrolling: true,
                    cursorBlinking: 'smooth', cursorSmoothCaretAnimation: 'on',
                  }}
                />
              ) : (
                <Editor
                  language="python" theme={monacoTheme}
                  beforeMount={handleEditorWillMount}
                  value={script}
                  options={{
                    readOnly: false, minimap: { enabled: false }, scrollBeyondLastLine: false,
                    fontSize, lineHeight: Math.round(fontSize * 1.5),
                    fontFamily: "'JetBrains Mono','Fira Code','Cascadia Code',monospace",
                    padding: { top: 10, bottom: 10 }, smoothScrolling: true,
                    cursorBlinking: 'smooth', cursorSmoothCaretAnimation: 'on',
                  }}
                />
              )}
            </div>
          </div>
        ) : (
          /* SPLIT VIEW (Code top, Viewport bottom) */
          <>
            <div style={{ height: `${splitPct}%` }} className="min-h-0 overflow-hidden flex flex-col">
              <div className="px-3 py-1 bg-flinch-panel/40 border-b border-flinch-border-dim/40 text-2xs font-mono text-flinch-text-muted flex items-center justify-between shrink-0">
                <span>Python (bpy)</span>
                <span>{currentAttempt ? `Attempt ${activeAttemptIndex + 1}` : 'Live Editor'}</span>
              </div>
              <div className="flex-1 min-h-0">
                {isDiffMode && (astDiff ? hasAstRewrite : previousAttempt) ? (
                  <DiffEditor
                    language="python" theme={monacoTheme}
                    beforeMount={handleEditorWillMount}
                    original={diffOriginal}
                    modified={script}
                    options={{
                      readOnly: false, minimap: { enabled: false }, scrollBeyondLastLine: false,
                      renderSideBySide: false, fontSize, lineHeight: Math.round(fontSize * 1.5),
                      fontFamily: "'JetBrains Mono','Fira Code','Cascadia Code',monospace",
                      padding: { top: 10, bottom: 10 }, smoothScrolling: true,
                      cursorBlinking: 'smooth', cursorSmoothCaretAnimation: 'on',
                    }}
                  />
                ) : (
                  <Editor
                    language="python" theme={monacoTheme}
                    beforeMount={handleEditorWillMount}
                    value={script}
                    options={{
                      readOnly: false, minimap: { enabled: false }, scrollBeyondLastLine: false,
                      fontSize, lineHeight: Math.round(fontSize * 1.5),
                      fontFamily: "'JetBrains Mono','Fira Code','Cascadia Code',monospace",
                      padding: { top: 10, bottom: 10 }, smoothScrolling: true,
                      cursorBlinking: 'smooth', cursorSmoothCaretAnimation: 'on',
                    }}
                  />
                )}
              </div>
            </div>

            {/* Drag handle */}
            <div
              onMouseDown={onMouseDown}
              className="h-2 bg-flinch-border-dim/80 hover:bg-flinch-accent/80 cursor-row-resize flinch-transition shrink-0 flex items-center justify-center group"
              title="Drag to resize code / viewport split"
            >
              <div className="w-8 h-0.5 rounded-full bg-flinch-text-muted/40 group-hover:bg-white" />
            </div>

            {/* BOTTOM: Frame Scrubber / Viewport Canvas */}
            <div style={{ height: `${100 - splitPct}%` }} className="min-h-0 overflow-hidden flex flex-col">
              <FrameScrubber
                script={script}
                frameRange={frameRange}
              />
            </div>
          </>
        )}
      </div>
      {guideOpen && <GuideDock guide={guide} onClose={() => setGuideOpen(false)} />}
      </div>

      {/* ── Error / Diagnostics Panel ───────────────────────── */}
      {hasError && currentAttempt?.harness_result && (
        <div className="border-t border-flinch-error/20 bg-flinch-deep shrink-0">
          <button
            onClick={() => setErrorExpanded(!errorExpanded)}
            className="w-full flex items-center gap-2 px-4 py-2 text-flinch-error hover:bg-flinch-error/10 flinch-transition text-base font-bold bg-flinch-deep border-b border-flinch-error/20"
          >
            {errorExpanded ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
            <AlertCircle size={16} />
            <span className="uppercase tracking-wider font-mono">[TERMINAL] {currentAttempt.harness_result.stage} ERROR</span>
            {currentAttempt.harness_result.error && (
              <span className="ml-2 text-xs text-flinch-error/70 font-mono truncate">
                {currentAttempt.harness_result.error.type}
              </span>
            )}
          </button>
          {errorExpanded && (
            <div className="max-h-64 overflow-y-auto px-4 pb-4 flinch-slide-in space-y-3 bg-flinch-base border-t border-flinch-border-dim">
              {currentAttempt.harness_result.error && (
                <div className="font-mono text-sm leading-relaxed mt-2">
                  <div className="text-flinch-error font-bold mb-2 text-base uppercase border-l-4 border-flinch-error pl-2">
                    {currentAttempt.harness_result.error.type}: {currentAttempt.harness_result.error.message}
                  </div>
                  {currentAttempt.harness_result.error.traceback && (
                    <pre className="text-flinch-text-dim whitespace-pre-wrap text-xs leading-relaxed bg-flinch-deep p-3 rounded-md border border-flinch-border">
                      {currentAttempt.harness_result.error.traceback}
                    </pre>
                  )}
                </div>
              )}
              {currentAttempt.harness_result.checks.filter(c => !c.passed).length > 0 && (
                <div className="space-y-1.5">
                  <div className="text-xs font-semibold text-flinch-warning">Failing Checks</div>
                  {currentAttempt.harness_result.checks.filter(c => !c.passed).map(c => (
                    <div key={c.id} className="flex items-center gap-2 text-2xs font-mono text-flinch-warning/80">
                      <span className="text-flinch-error">✕</span>
                      <span className="font-semibold">{c.id}</span>
                      <span className="text-flinch-text-muted">{c.detail}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* ── Success info bar ────────────────────────────────── */}
      {isSuccess && currentAttempt?.harness_result?.scene_stats && (
        <div className="px-4 py-2 border-t border-flinch-success/20 bg-flinch-success/5 flex items-center gap-3 text-2xs text-flinch-text-muted font-mono shrink-0">
          <CheckCircle2 size={12} className="text-flinch-success shrink-0" />
          <span>{currentAttempt.harness_result.scene_stats.counts.mesh}M {currentAttempt.harness_result.scene_stats.counts.light}L {currentAttempt.harness_result.scene_stats.counts.camera}C</span>
          <span className="text-flinch-border">|</span>
          <span>
            {currentAttempt.harness_result.scene_stats.frame_range[0]}–
            {currentAttempt.harness_result.scene_stats.frame_range[1]} @{currentAttempt.harness_result.scene_stats.fps}fps
          </span>
          <span className="text-flinch-border">|</span>
          <span>{currentAttempt.harness_result.duration_ms}ms</span>
        </div>
      )}

      {/* ── AST rewrite audit bar ───────────────────────────── */}
      {rewrites.length > 0 && (
        <div className="px-4 py-2 border-t border-flinch-border-dim bg-flinch-panel/60 shrink-0">
          <div className="text-2xs font-mono text-flinch-text-muted mb-1">
            AST compatibility rewrites applied ({rewrites.length}) — toggle "AST Δ" above to inspect
          </div>
          <div className="flex flex-wrap gap-x-4 gap-y-0.5">
            {rewrites.map((r, i) => (
              <span key={i} className="text-2xs font-mono text-flinch-text-dim" title={r.reason}>
                <span className="text-flinch-warning">{r.rule_id}</span>
                {r.line ? ` @L${r.line}` : ''}: {r.before} → {r.after}
              </span>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
