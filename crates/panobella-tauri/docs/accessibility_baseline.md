# Panobella UI Accessibility Baseline

This document captures the minimum accessibility baseline enforced in the Tauri UI.

## Contrast

Targets:

- Normal text and iconography used as text: WCAG AA (>= 4.5:1).
- Focus indicators: >= 3:1 against common surfaces.

Enforcement:

- `crates/panobella-tauri/src/a11y/contrast.test.ts` asserts contrast ratios for the critical color pairs.
- The canonical UI colors are CSS variables in `crates/panobella-tauri/src/workbench/theme.css`, mirrored in `src/workbench/tokens.ts`.

## Focus

- A consistent focus ring is applied via `:focus-visible` in `crates/panobella-tauri/src/styles.css`.
- Avoid removing outlines unless replacing them with an equivalent visible indicator.

## Labels

- All interactive controls must have an accessible name.
- Icon-only buttons must include `aria-label`.
