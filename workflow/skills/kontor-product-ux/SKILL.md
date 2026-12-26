---
name: kontor-product-ux
description: Design or review Kontor product UI, including native Paseo pages, responsive layouts, selectors, helper text and data warnings. Not agent messages or general documentation.
---

# Kontor product UX

Apply these product defaults when creating or changing Kontor UI. Reuse existing host components and visual tokens. The current user brief governs exceptions; keep data meaning and complete functionality intact.

## Mobile first for advanced daily users

**Kontor is designed exclusively for advanced users who work in it for hours every day.** Make routine work intuitive, fast and equally comfortable on phones, tablets, desktops and larger displays. Assume domain knowledge. Keep controls discoverable through familiar labels, consistent placement and visible state. Put introductory explanations and infrequent guidance behind contextual help.

**Design mobile first.** Start every design, prototype and review with the narrow phone layout. Name the decision the user is trying to make. Put the answer, its scope and the next useful action in the first viewport. Keep the full task possible by touch, including recovery when data is missing or an action fails.

- **Fit more useful information in less space.** Use compact aligned rows, shared headings, consistent units and stable positions for frequently compared values. Cut redundant labels, decorative space and repeated instructions before reducing legibility or touch targets. Keep important comparisons visible together.
- **Optimize for repeated work.** Keep frequent actions within reach. Preserve relevant filters, selection, scroll and focus through drill-down and return, within the same scope. Avoid unnecessary taps, pointer travel and layout shifts on refresh. Support direct keyboard operation on large screens.
- **Overview is for supervision.** Lead with work that needs a decision, what is affected and when intervention matters. When nothing needs attention, keep the summary compact. Show gaps in coverage so silence cannot be mistaken for success.
- **Make the answer easy to scan.** Prefer a labelled bar, trend or status with a value and unit over repeated paragraphs. Keep the critical warning visible and put full lists, accounting detail and explanations one tap away. Never rely on colour or hover alone.
- **Use the extra width.** Design a deliberate large-screen layout. Add side-by-side comparisons, aligned columns or a persistent detail pane where they help. Preserve the same priorities, filters and actions as on the phone.

## Prototype first, then production

Kontor has a production prototype: `apps/kontor-prototype` in the Kontor repository. It draws the real plugin source from `apps/paseo-plugin` in a browser with example data. Nothing is installed into Paseo.

**Usually, show a visible plugin change there first. Move it to production after the owner has approved what they saw.**

1. Change the plugin source on the ticket's branch. The prototype draws that source, so there is no second version to keep.
2. Add or reuse a scenario with fictional data that shows every state the change touches.
3. Show the owner the running scenario, with pictures at phone and desktop width.
4. After approval, finish tests and review. Merge into the main branch and install only if your task gives you that authority. Then check the installed plugin.

Skip the prototype when nothing visible changes, when the change only restores a look that was already agreed, or when the owner says so. In the Kontor repository, `apps/kontor-prototype/README.md` explains how to run it. The prototype imitates the Paseo host, so it does not replace the check in the installed app.

## Copy: short enough to scan

These are **Kontor English drafting targets**, not universal standards or hard limits. Rewrite excess; never truncate essential meaning, invent abbreviations, shrink text, or clamp warnings to hit a count. Allow translation, wrapping and larger text.

| Content | Preferred length (Kontor default) | Rule |
|---|---|---|
| Field/metric label | 1–4 words | Keep visible; name the thing and necessary unit/basis. |
| Action | 1–3 words | Name the outcome: “View coverage”, “Export CSV”. |
| Status | 1–5 words | State a fact: “12 sessions unpriced”; use a warning if its consequence is unclear. |
| Essential hint | One short sentence, aim ≤15 words | Only information needed to complete the current task. |
| Data warning | One sentence, aim ≤20 words, plus action if useful | State condition and consequence; show near affected data while relevant. |
| Complex alert | Short title and 1–2 short sentences, aim ≤35 body words | Add a next step; put supporting detail behind a link/disclosure. |

Labels stay clear and visible; placeholders and icons do not replace them. Hints stay brief [1]. Notifications explain the issue and useful action without repeating the title [2]. Example: **“12 sessions are unpriced; the total is a lower bound.”** Action: **“View coverage”**. Keep the cost label **“API-equivalent cost”**; put pricing methodology behind help.

## Layout and interaction

- **Show work, not instructions.** Put useful data/actions in the first phone viewport. Use compact navigation; do not stack every page link and filter above the content. Adapt mobile hierarchy instead of shrinking desktop.
- **Disclose secondary help.** Place a contextual ⓘ beside the section/field. Short definitions use a small anchored popover; long explanations use an explicit expandable help area. Group duplicate help. Keep essential labels, active scope/comparison, compact legends and actual error/data-quality consequences visible; do not hide them in help [3].
- **Dropdowns float.** Use trigger-anchored overlays outside layout flow, including inside sheets. Opening/closing must not shift content or page scroll. Constrain/flip at edges and scroll long options internally. Preserve single/multi-selection; add search only when useful. No ordinary selector opens a centered or dimming dialog. Help areas may expand in flow; dropdowns may not.
- **Reserve interruption.** Use dialogs for a focused task or necessary confirmation, not routine selection or definitions. Warnings describe a real current condition; consolidate repeated warnings without losing their scope. Warnings use text, not colour alone. Persistent data problems need an inline indicator, not only a disappearing toast [2].
- **Make help and controls operable.** Support tap and keyboard, contextual accessible names, visible focus, current/expanded state, dismissal and sensible focus return. No hover-only help; where hover exists, its content stays readable and dismissible [4]. Kontor targets comfortable 44×44 hit areas; the W3C reference uses CSS pixels on web [5]. Respect native platform sizing; this is not platform certification. Use supported native SDK semantics, not unsupported web ARIA casts.
- **Keep dense data usable.** Reflow the page; confine necessary two-dimensional scrolling to charts/tables [6]. Preserve full data access, units and complete exports. Never present unknown or unpriced values as a real zero; keep their flag and consequence visible. Do not discard series to fit a phone.

## Check the change

Apply shared fixes to all callers. Check the phone first at 320 and 390 logical pixels, including increased text size. Verify the first viewport and complete the primary task by touch. Repeat the same workflow on tablet and desktop with appropriate touch, pointer and keyboard input. Run it several times to catch unnecessary steps, lost context, hard-to-compare values and fatigue from repeated scrolling. Cover both themes, closed and open controls, dropdown stability, focus, scrolling and relevant empty, error and incomplete states. Capture settled inputs and scroll positions. Distinguish browser emulation from physical-device verification.

[1]: https://design-system.service.gov.uk/components/text-input/#how-it-works
[2]: https://www.carbondesignsystem.com/building-blocks/core/components/notification/guidelines#content
[3]: https://www.nngroup.com/articles/progressive-disclosure/
[4]: https://www.w3.org/WAI/WCAG22/Understanding/content-on-hover-or-focus.html
[5]: https://www.w3.org/WAI/WCAG22/Understanding/target-size-enhanced.html
[6]: https://www.w3.org/WAI/WCAG22/Understanding/reflow.html
