// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// The widget tree owns every command and value. These elements expose its semantics
// and translate browser selection offsets (UTF-16) back to AccessKit positions.
const roles = {
  Button: 'button', DefaultButton: 'button', CheckBox: 'checkbox', RadioButton: 'radio',
  Switch: 'switch', Slider: 'slider', SpinButton: 'spinbutton', ComboBox: 'combobox',
  MenuBar: 'menubar', Menu: 'menu', MenuItem: 'menuitem', MenuItemCheckBox: 'menuitemcheckbox',
  MenuItemRadio: 'menuitemradio', List: 'list', ListBox: 'listbox', ListItem: 'listitem',
  ListBoxOption: 'option', TabList: 'tablist', Tab: 'tab', TabPanel: 'tabpanel', Link: 'link',
  Toolbar: 'toolbar', Tooltip: 'tooltip', Grid: 'grid', Row: 'row', Cell: 'gridcell', GridCell: 'gridcell', Tree: 'tree', TreeItem: 'treeitem',
  ProgressIndicator: 'progressbar', Heading: 'heading', Image: 'img', Dialog: 'dialog',
  Canvas: 'application', Group: 'group', Status: 'status', Alert: 'alert',
};
const attr = (el, key, value) => {
  if (value == null) el.removeAttribute(key);
  else if (el.getAttribute(key) !== String(value)) el.setAttribute(key, value);
};

export function accessibilityBridge(container, input, canvas, action) {
  const elements = new Map();
  const parking = input.parentElement;
  let focused, editing, mirrored, requestedFocus, selectionStart, selectionEnd;
  let navigate = false, syncing = false;
  input.tabIndex = -1;
  input.setAttribute('aria-hidden', 'true');
  canvas.addEventListener('pointerdown', () => { navigate = false; });
  canvas.addEventListener('keydown', e => { if (e.key === 'Tab') navigate = true; });

  container.addEventListener('focusin', e => {
    if (syncing || e.target === input) return;
    navigate = true;
    const id = e.target.dataset.widget;
    if (id) {
      requestedFocus = id;
      action(id, 'focus');
      action(id, 'scrollIntoView');
    }
  });
  container.addEventListener('click', e => {
    if (e.target === input) return;
    const el = e.target.closest('[data-widget]');
    if (!el || el.getAttribute('aria-disabled') === 'true') return;
    if (el.tabIndex === 0) el.focus({ preventScroll: true });
    if (el.dataset.click) action(el.dataset.widget, 'click');
  });
  function render(update) {
    focused = update.focus;
    editing = update.nodes.find(node => node.id === focused && node.text);
    const retained = new Set(), counts = new Map();
    for (const node of update.nodes) {
      let el = elements.get(node.id);
      if (!el) {
        el = document.createElement('div');
        el.dataset.widget = node.id;
        el.id = `runebender-widget-${node.id}`;
        elements.set(node.id, el);
      }
      retained.add(node.id);
      const parent = elements.get(node.parent) || container;
      const index = counts.get(parent) || 0;
      counts.set(parent, index + 1);
      if (parent.children[index] !== el) parent.insertBefore(el, parent.children[index] || null);
      const decorativeCanvas = node.role === 'Canvas' && !node.focusable && !node.clickable;
      const role = node.text ? 'textbox' : decorativeCanvas ? (node.label ? 'img' : null)
        : roles[node.role] || (node.clickable ? 'button' : null);
      attr(el, 'role', role);
      attr(el, 'aria-label', node.label || node.placeholder || (node.role === 'Canvas' ? node.description : null));
      attr(el, 'aria-description', node.description);
      attr(el, 'aria-keyshortcuts', node.keyShortcuts);
      attr(el, 'aria-activedescendant', node.activeDescendant ? `runebender-widget-${node.activeDescendant}` : null);
      attr(el, 'aria-disabled', node.disabled || null);
      attr(el, 'aria-readonly', node.readOnly || null);
      const checked = { True: 'true', False: 'false', Mixed: 'mixed' }[node.checked];
      attr(el, 'aria-checked', role === 'button' ? null : checked);
      attr(el, 'aria-pressed', role === 'button' ? checked : null);
      attr(el, 'aria-expanded', node.expanded);
      attr(el, 'aria-selected', node.selected);
      attr(el, 'aria-valuenow', node.numeric);
      attr(el, 'aria-valuemin', node.min);
      attr(el, 'aria-valuemax', node.max);
      attr(el, 'data-click', node.clickable ? '1' : null);
      const focusable = (node.focusable || node.clickable || node.text) && !node.disabled;
      attr(el, 'tabindex', focusable ? (node.role === 'GridCell' ? -1 : 0) : null);
      if ((node.role === 'Label' || node.text) && input.parentElement !== el) {
        const value = node.value || (node.role === 'Label' ? node.label : '') || '';
        if (el.textContent !== value) el.textContent = value;
      }
      el.classList.toggle('accessible-widget', Boolean(node.bounds));
      if (node.bounds) {
        const [x, y, w, h] = node.bounds;
        el.style.left = `${x}px`;
        el.style.top = `${y}px`;
        el.style.width = `${Math.max(0, w)}px`;
        el.style.height = `${Math.max(0, h)}px`;
      } else {
        for (const property of ['left', 'top', 'width', 'height']) el.style.removeProperty(property);
      }
    }
    for (const [id, el] of elements) if (!retained.has(id)) { el.remove(); elements.delete(id); }
  }

  function feedback(state, composing) {
    const owned = document.activeElement === canvas || document.activeElement === input || container.contains(document.activeElement);
    syncing = true;
    try {
      if (state.access) render(state.access);
      // Commands change the widget immediately; the new AccessKit tree follows at redraw.
      // Keep native Tab focus in place until Masonry acknowledges the target.
      if (requestedFocus && !state.access) return;
      requestedFocus = undefined;
      const field = state.ime && editing;
      const entering = field && mirrored?.id !== field.id;
      if (mirrored && mirrored.id !== field?.id) {
        const old = elements.get(mirrored.id);
        parking.append(input);
        if (old) {
          attr(old, 'role', 'textbox');
          attr(old, 'tabindex', mirrored.disabled ? null : 0);
          attr(old, 'aria-label', mirrored.label || mirrored.placeholder);
          const previous = state.access?.nodes.find(node => node.id === mirrored.id) || mirrored;
          old.textContent = previous.value || '';
        }
        input.value = '';
      }
      mirrored = field || undefined;
      if (field) {
        const el = elements.get(field.id);
        // Put the actual editing surface in the original widget's tab and reading order.
        attr(el, 'role', null);
        attr(el, 'tabindex', null);
        attr(el, 'aria-label', null);
        if (input.parentElement !== el) el.replaceChildren(input);
        attr(input, 'aria-label', field.label || field.placeholder || 'Editor text');
        attr(input, 'aria-description', field.description);
        input.readOnly = !!field.readOnly;
        if (!composing && (entering || state.access)) {
          const value = field.value || '';
          if (input.value !== value) input.value = value;
          const [a, b] = field.selection || [value.length, value.length];
          const dir = a > b ? 'backward' : 'forward';
          if (input.selectionStart !== Math.min(a, b) || input.selectionEnd !== Math.max(a, b) ||
              (a !== b && input.selectionDirection !== dir)) {
            input.setSelectionRange(Math.min(a, b), Math.max(a, b), dir);
          }
          // A native control may normalize a range (for example line endings or a
          // temporarily shorter value). Its asynchronous select event is an echo.
          const backward = input.selectionDirection === 'backward';
          selectionStart = backward ? input.selectionEnd : input.selectionStart;
          selectionEnd = backward ? input.selectionStart : input.selectionEnd;
        }
      } else {
        attr(input, 'aria-label', 'Runebender text input');
        attr(input, 'aria-description', null);
        input.readOnly = false;
      }
      if (state.ime) {
        input.removeAttribute('aria-hidden');
        input.tabIndex = field ? 0 : -1;
        if (owned && document.activeElement !== input) input.focus({ preventScroll: true });
      } else {
        const target = navigate && elements.get(focused);
        if (owned && state.access && target?.tabIndex === 0) target.focus({ preventScroll: true });
        else if (owned && (document.activeElement === input || document.activeElement === document.body)) {
          canvas.focus({ preventScroll: true });
        }
        input.tabIndex = -1;
        input.setAttribute('aria-hidden', 'true');
      }
    } finally { syncing = false; }
  }
  function selection() {
    if (syncing || !mirrored || document.activeElement !== input) return;
    const forward = input.selectionDirection !== 'backward';
    const a = forward ? input.selectionStart : input.selectionEnd;
    const b = forward ? input.selectionEnd : input.selectionStart;
    if (selectionStart !== a || selectionEnd !== b) {
      selectionStart = a;
      selectionEnd = b;
      action(editing.id, 'selection', a, b);
    }
  }
  function replaceRange(start, end) {
    if (!mirrored || document.activeElement !== input) return false;
    action(mirrored.id, 'selection', start, end);
    return true;
  }
  return {
    feedback, selection, replaceRange,
    revealField() { if (mirrored) action(mirrored.id, 'scrollIntoView'); },
    get mirroredValue() { return mirrored ? mirrored.value || '' : null; },
    contains: el => container.contains(el),
  };
}
