/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  SEQUENCE_TIMEOUT_MS,
  eventToKeys,
  findBinding,
  hasSequencePrefix,
  isSequenceExpired,
  sequenceStep,
} from "@palim/keybindings";
import type { BindingScope, CommandId } from "@palim/keybindings";
import {
  focusEditor,
  focusFilterQuery,
  focusFindQuery,
  focusSearchQuery,
  isEditableTarget,
} from "@/lib/dom";
import { terminalKeyDecision } from "@/lib/terminal";
import { editor } from "@/state/editor.svelte";
import { keyBindings } from "@/state/keybindings.svelte";
import { settings } from "@/state/settings.svelte";
import { terminal } from "@/state/terminal.svelte";

/* Keyboard dispatch.
 *
 * Every command goes through the binding list: global commands in
 * both modes, normal-scope commands in Normal mode, and sequences
 * of up to three chords ("space e", "g g") through a
 * pending-prefix state shown in the status bar. A pending
 * prefix expires after SEQUENCE_TIMEOUT_MS, so a stale prefix
 * never eats a later key. Rebinding in Settings therefore
 * rebinds dispatch.
 *
 * Hardcoded, deliberately not bindings: the editing primitives
 * (arrows, Home/End, PageUp/PageDown, Enter, Backspace, Delete,
 * Tab, typing) plus ctrl+y redo. Clipboard and select-all are
 * bindings like every other command. The normal-mode line
 * motions "0" and "$" are
 * also primitives; they have no command in the binding list. */

const EDITABLE_GLOBAL: ReadonlySet<CommandId> = new Set([
  "palette",
  "searchFolder",
  "focusMode",
  "settings",
  "save",
  "newFile",
  "openFile",
  "openDirectory",
  "filterLines",
  "splitRight",
  "splitDown",
  "focusNextGroup",
  "focusPreviousGroup",
  "focusGroup1",
  "focusGroup2",
  "focusGroup3",
  "toggleTerminal",
  "newTerminal",
]);

const WELCOME_COMMANDS: ReadonlySet<CommandId> = new Set([
  "newFile",
  "openFile",
  "openDirectory",
  "palette",
  "focusMode",
  "settings",
  "searchFolder",
  "panelFiles",
  "panelSearch",
  "panelGit",
  "panelLayers",
  "panelOutline",
  "splitRight",
  "splitDown",
  "focusNextGroup",
  "focusPreviousGroup",
  "focusGroup1",
  "focusGroup2",
  "focusGroup3",
  "closeGroup",
  "closeTab",
  "toggleTerminal",
  "newTerminal",
]);

function dispatch(command: CommandId): void {
  const { line, column } = editor.cursor;
  const extend = editor.selecting;
  const lastLine = editor.stats ? editor.stats.lines - 1 : 0;
  switch (command) {
    case "palette":
      editor.paletteOpen = !editor.paletteOpen;
      break;
    case "newFile":
      void editor.newDocument().then(focusEditor);
      break;
    case "openFile":
      void editor.openFile().then(focusEditor);
      break;
    case "openDirectory":
      void editor.openDirectory().then(focusEditor);
      break;
    case "save":
      void editor.save();
      break;
    case "saveAs":
      void editor.saveAs();
      break;
    case "closeTab":
      void editor.closeActiveTab();
      break;
    case "undo":
    case "undoNormal":
      void editor.undo();
      break;
    case "redo":
    case "redoNormal":
      void editor.redo();
      break;
    case "selectAll":
      void editor.selectAll();
      break;
    case "cut":
      void editor.cutSelection();
      break;
    case "copy":
      void editor.copySelection();
      break;
    case "paste":
      void editor.paste();
      break;
    case "find":
      void editor.openFind().then(focusFindQuery);
      break;
    case "replace":
      void editor.openFind({ replace: true }).then(focusFindQuery);
      break;
    case "findNext":
      void editor.findStep(1);
      break;
    case "findPrevious":
      void editor.findStep(-1);
      break;
    case "filterLines":
      void editor.openFilter().then(focusFilterQuery);
      break;
    case "followTail":
      editor.toggleFollowTail();
      break;
    case "splitRight":
      void editor.splitEditor("row").then(focusEditor);
      break;
    case "splitDown":
      void editor.splitEditor("column").then(focusEditor);
      break;
    case "openToSide":
      void editor.openActiveToSide().then(focusEditor);
      break;
    case "focusNextGroup":
      void editor.focusNeighborGroup(1).then(focusEditor);
      break;
    case "focusPreviousGroup":
      void editor.focusNeighborGroup(-1).then(focusEditor);
      break;
    case "focusGroup1":
      void editor.focusGroupAt(0).then(focusEditor);
      break;
    case "focusGroup2":
      void editor.focusGroupAt(1).then(focusEditor);
      break;
    case "focusGroup3":
      void editor.focusGroupAt(2).then(focusEditor);
      break;
    case "closeGroup":
      void editor.closeGroup().then(focusEditor);
      break;
    case "completion":
      void editor.triggerCompletion();
      break;
    case "hover":
      void editor.showHover();
      break;
    case "goToDefinition":
      void editor.goToDefinition();
      break;
    case "renameSymbol":
      void editor.lsp.renameSymbol();
      break;
    case "findReferences":
      void editor.lsp.findReferences();
      break;
    case "codeActions":
      void editor.lsp.showCodeActions();
      break;
    case "signatureHelp":
      void editor.lsp.showSignatureHelp();
      break;
    case "focusMode":
      editor.toggleFocusMode();
      focusEditor();
      break;
    case "settings":
      editor.togglePanel("settings");
      break;
    case "toggleTerminal": {
      const wasOpen = terminal.open;
      terminal.toggle();
      if (wasOpen) focusEditor();
      break;
    }
    case "newTerminal":
      terminal.newTerminal();
      break;
    case "searchFolder":
    case "panelSearch":
      void editor.openSearch().then(focusSearchQuery);
      break;
    case "panelFiles":
      editor.togglePanel("files");
      break;
    case "panelGit":
      editor.togglePanel("git");
      break;
    case "panelLayers":
      editor.togglePanel("layers");
      break;
    case "panelOutline":
      editor.toggleOutline();
      break;
    case "normalMode":
      if (editor.mode === "insert") editor.setMode("normal");
      else editor.clearSelection();
      break;
    case "insertMode":
      editor.setMode("insert");
      break;
    case "appendMode":
      void editor.moveCursor(line, column + 1, false);
      editor.setMode("insert");
      break;
    case "moveLeft":
      void editor.moveCursor(line, Math.max(0, column - 1), extend);
      break;
    case "moveRight":
      void editor.moveCursor(line, column + 1, extend);
      break;
    case "moveUp":
      void editor.moveCursor(Math.max(0, line - 1), column, extend);
      break;
    case "moveDown":
      void editor.moveCursor(Math.min(lastLine, line + 1), column, extend);
      break;
    case "wordForward":
      void editor.wordMove(1);
      break;
    case "wordBack":
      void editor.wordMove(-1);
      break;
    case "goTop":
      void editor.moveCursor(0, 0, extend);
      break;
    case "goBottom":
      void editor.moveCursor(lastLine, 0, extend);
      break;
    case "toggleSelect":
      editor.toggleSelect();
      break;
    case "deleteChar":
      void editor.deleteChar();
      break;
    case "leader":
      /* Prefix only: sequences carry the actions. The pending
       * state in the status bar is the feedback. */
      break;
  }
}

/** Attach the window keydown dispatcher; returns a detach function. */
export function attachKeyboard(): () => void {
  let pending = "";
  let pendingSince = 0;
  let pendingTerminal = "";
  let pendingTerminalSince = 0;
  let expiryTimer: ReturnType<typeof setTimeout> | null = null;
  const clearExpired = (): void => {
    const now = Date.now();
    if (pending && isSequenceExpired(pendingSince, now)) pending = "";
    if (pendingTerminal && isSequenceExpired(pendingTerminalSince, now)) {
      pendingTerminal = "";
    }
    editor.pendingKeys = pending || pendingTerminal;
  };
  const armExpiry = (): void => {
    if (expiryTimer !== null) clearTimeout(expiryTimer);
    expiryTimer = setTimeout(clearExpired, SEQUENCE_TIMEOUT_MS);
  };
  const setPending = (keys: string): void => {
    pending = keys;
    pendingSince = Date.now();
    editor.pendingKeys = keys;
    if (keys) armExpiry();
  };
  const setPendingTerminal = (keys: string): void => {
    pendingTerminal = keys;
    pendingTerminalSince = Date.now();
    editor.pendingKeys = keys || pending;
    if (keys) armExpiry();
  };
  const scope = (): BindingScope =>
    editor.mode === "normal" ? "normal" : "global";

  const onKeyDown = (event: KeyboardEvent): void => {
    if (keyBindings.capturing) return; // Settings capture owns keys.
    if (editor.menuOpen) return; // The open menu owns keys, Escape included.
    if (editor.encodingMenu && event.key === "Escape") {
      event.preventDefault();
      editor.encodingMenu = null;
      focusEditor();
      return;
    }
    if (editor.pendingClose) {
      /* The dialog owns keys; Escape cancels the close. */
      event.preventDefault();
      if (event.key === "Escape") {
        void editor.confirmClose("cancel").then(focusEditor);
      }
      return;
    }
    if (editor.pendingEncodingReopen) {
      event.preventDefault();
      if (event.key === "Escape") {
        editor.cancelEncodingReopen();
        focusEditor();
      }
      return;
    }
    if (editor.saveAsPrompt && !isEditableTarget(event.target)) {
      event.preventDefault();
      if (event.key === "Escape") {
        editor.cancelSaveAs();
        focusEditor();
      }
      return;
    }
    const chord = eventToKeys(event);
    const mod = event.ctrlKey || event.metaKey;
    /* An expired prefix is forgotten before this key is read,
     * so the key is never eaten by a stale sequence. */
    clearExpired();

    if (editor.paletteOpen) {
      if (
        chord &&
        findBinding(keyBindings.bindings, chord, scope())?.command ===
          "palette"
      ) {
        event.preventDefault();
        editor.paletteOpen = false;
        focusEditor();
      } else if (
        event.key === "Escape" &&
        !isEditableTarget(event.target)
      ) {
        event.preventDefault();
        editor.paletteOpen = false;
        focusEditor();
      }
      return; // The palette input handles its own keys.
    }

    /* Inside the terminal emulator, keys belong to the shell.
     * Only the toggle and new-terminal commands are
     * intercepted, however they are rebound (chord, sequence,
     * either scope), and interception stops the event so the
     * shell never sees it. Editor shortcuts never leak in, and
     * Escape reaches programs running in the terminal. */
    if (
      event.target instanceof HTMLElement &&
      event.target.closest(".terminal-host")
    ) {
      const decision = terminalKeyDecision(
        keyBindings.bindings,
        chord,
        pendingTerminal,
      );
      if (decision.action === "dispatch") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal("");
        dispatch(decision.command);
      } else if (decision.action === "pending") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal(decision.pending);
      } else if (decision.action === "swallow") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal("");
      }
      return;
    }

    /* Panel chrome (tabs, buttons, separator) is not the
     * shell: global commands still work there, the terminal
     * commands work however they are rebound (a sequence
     * started on the chrome completes there, sharing the
     * pending state with the emulator), and the control's own
     * keys (arrows on tabs and the separator, Enter and Space
     * on buttons) are never swallowed unless they complete or
     * extend a pending terminal sequence. */
    if (
      event.target instanceof HTMLElement &&
      event.target.closest(".terminal-panel")
    ) {
      const decision = terminalKeyDecision(
        keyBindings.bindings,
        chord,
        pendingTerminal,
      );
      if (decision.action === "dispatch") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal("");
        dispatch(decision.command);
        return;
      }
      if (decision.action === "pending") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal(decision.pending);
        return;
      }
      if (decision.action === "swallow") {
        event.preventDefault();
        event.stopPropagation();
        setPendingTerminal("");
        return;
      }
      const binding = findBinding(keyBindings.bindings, chord, "global");
      if (binding && EDITABLE_GLOBAL.has(binding.command)) {
        event.preventDefault();
        event.stopPropagation();
        dispatch(binding.command);
      }
      return;
    }
    if (pendingTerminal) setPendingTerminal("");

    if (isEditableTarget(event.target)) {
      /* Inputs keep their keys; a few global commands still work. */
      if (chord) {
        const binding = findBinding(keyBindings.bindings, chord, "global");
        if (binding && EDITABLE_GLOBAL.has(binding.command)) {
          event.preventDefault();
          dispatch(binding.command);
        }
      }
      return;
    }

    /* Advance a pending sequence ("space e", "g g", up to
     * three chords). An unknown completion is swallowed,
     * never typed; an expired prefix was already forgotten
     * above, so this key would have been read fresh. A lone
     * modifier (empty chord) is the first half of a modified
     * second or third chord: sequenceStep keeps the prefix
     * pending and setPending refreshes its expiry. */
    if (pending) {
      event.preventDefault();
      const step = sequenceStep(keyBindings.bindings, pending, chord, scope());
      if (step.action === "pending") {
        setPending(step.pending);
      } else {
        setPending("");
        if (
          step.action === "dispatch" &&
          (editor.stats || WELCOME_COMMANDS.has(step.binding.command))
        ) {
          dispatch(step.binding.command);
        }
      }
      return;
    }

    /* Start a sequence when this chord prefixes one in the
     * current scope: normal sequences in Normal mode, global
     * sequences in either mode. This makes the leader binding
     * itself a pure prefix while any sequence uses it. */
    if (
      chord &&
      hasSequencePrefix(keyBindings.bindings, chord, scope())
    ) {
      event.preventDefault();
      setPending(chord);
      return;
    }

    if (!editor.stats) {
      /* Welcome sheet: global commands that need no document. */
      if (chord) {
        const binding = findBinding(keyBindings.bindings, chord, scope());
        if (binding && WELCOME_COMMANDS.has(binding.command)) {
          event.preventDefault();
          dispatch(binding.command);
        }
      }
      return;
    }


    /* The completion popup owns navigation keys while open. */
    if (editor.completion) {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        editor.moveCompletion(1);
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        editor.moveCompletion(-1);
        return;
      }
      if (event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        void editor.acceptCompletion().then(focusEditor);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        editor.closeCompletion();
        return;
      }
    }
    if (editor.hover && event.key === "Escape") {
      event.preventDefault();
      editor.closeHover();
      return;
    }
    /* References and code-action lists own navigation keys
     * while open, like the completion popup. */
    if (editor.references || editor.codeActions) {
      const move = editor.references
        ? editor.lsp.moveReferences.bind(editor.lsp)
        : editor.lsp.moveCodeActions.bind(editor.lsp);
      if (event.key === "ArrowDown") {
        event.preventDefault();
        move(1);
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        move(-1);
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        if (editor.references) void editor.lsp.openReference().then(focusEditor);
        else void editor.lsp.applyCodeAction().then(focusEditor);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        editor.lsp.closeReferences();
        editor.lsp.closeCodeActions();
        return;
      }
    }
    if (editor.signatureHelp && event.key === "Escape") {
      event.preventDefault();
      editor.lsp.closeSignatureHelp();
      return;
    }

    if (chord) {
      const binding = findBinding(keyBindings.bindings, chord, scope());
      if (binding) {
        event.preventDefault();
        dispatch(binding.command);
        return;
      }
    }

    /* Editing primitives (hardcoded; see the header note). */
    const { line, column } = editor.cursor;
    const extend = event.shiftKey || editor.selecting;
    const lastLine = editor.stats.lines - 1;
    const currentText = editor.lines[line - editor.topLine] ?? "";
    const handled = (run: () => void): void => {
      event.preventDefault();
      run();
    };

    if (mod) {
      switch (event.key.toLowerCase()) {
        case "y":
          handled(() => void editor.redo());
          return;
        default:
          /* Unbound modifier chords never reach the browser
           * (ctrl+r must not reload the editor). */
          event.preventDefault();
          return;
      }
    }

    switch (event.key) {
      case "ArrowLeft":
        handled(() => void editor.moveCursor(line, Math.max(0, column - 1), extend));
        return;
      case "ArrowRight":
        handled(() => void editor.moveCursor(line, column + 1, extend));
        return;
      case "ArrowUp":
        handled(() => void editor.moveCursor(Math.max(0, line - 1), column, extend));
        return;
      case "ArrowDown":
        handled(
          () => void editor.moveCursor(Math.min(lastLine, line + 1), column, extend),
        );
        return;
      case "Home":
        handled(() => void editor.moveCursor(line, 0, extend));
        return;
      case "End":
        handled(
          () => void editor.moveCursor(line, Array.from(currentText).length, extend),
        );
        return;
      case "PageDown":
        handled(
          () =>
            void editor.moveCursor(
              Math.min(lastLine, line + editor.viewportLines),
              column,
              extend,
            ),
        );
        return;
      case "PageUp":
        handled(
          () =>
            void editor.moveCursor(
              Math.max(0, line - editor.viewportLines),
              column,
              extend,
            ),
        );
        return;
      case "Escape":
        if (editor.findOpen) {
          handled(() => editor.closeFind());
        } else if (editor.mode === "normal") {
          handled(() => editor.clearSelection());
        }
        return;
      default:
        break;
    }

    if (editor.mode === "normal") {
      if (event.key === "0") {
        handled(() => void editor.moveCursor(line, 0, editor.selecting));
      } else if (event.key === "$") {
        handled(
          () =>
            void editor.moveCursor(
              line,
              Array.from(currentText).length,
              editor.selecting,
            ),
        );
      } else if (event.key.length === 1) {
        event.preventDefault(); // Unbound keys never insert text.
      }
      return;
    }

    /* Insert mode primitives. */
    switch (event.key) {
      case "Enter":
        handled(() => void editor.insertText("\n"));
        return;
      case "Backspace":
        handled(() => void editor.backspace());
        return;
      case "Delete":
        handled(() => void editor.deleteChar());
        return;
      case "Tab": {
        const { tabSize, insertSpaces } = settings.effective.editor;
        const text = insertSpaces
          ? " ".repeat(tabSize - (column % tabSize))
          : "\t";
        handled(() => void editor.insertText(text));
        return;
      }
      default:
        if (event.key.length === 1 && !event.altKey) {
          handled(() => {
            void editor.insertText(event.key);
            /* Call-site punctuation asks for signature help;
             * other typing refreshes an open popup. Both are
             * quiet: no signature here is not an error. */
            if (event.key === "(" || event.key === ",") {
              void editor.lsp.showSignatureHelp(true);
            } else if (event.key === ")") {
              editor.lsp.closeSignatureHelp();
            } else {
              editor.lsp.scheduleSignatureRefresh();
            }
          });
        }
    }
  };

  window.addEventListener("keydown", onKeyDown, { capture: true });
  return () => {
    if (expiryTimer !== null) clearTimeout(expiryTimer);
    window.removeEventListener("keydown", onKeyDown, { capture: true });
  };
}
