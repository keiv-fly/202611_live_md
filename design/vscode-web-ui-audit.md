# VS Code Web interface audit

Compared Folio with the rendered workbench on vscode.dev in Chromium on December 1, 2026. The references were **Light 2026** and **Dark 2026**, selected explicitly using VS Code’s color-theme picker. Folio’s Markdown editing modes, discussions, invitation flows and administration screens retain their own workflows and use the same visual conventions. [VS Code Web](https://vscode.dev/) · [Microsoft’s workbench design reference](https://code.visualstudio.com/blogs/2026/10/15/modern-ui)

![Original and updated Folio workspaces in light and dark themes](images/vscode-web-comparison.webp)

## Findings and changes

| Area | Original inconsistency | Change |
| --- | --- | --- |
| Workbench surfaces | Green-tinted chrome and an always-dark activity bar made the light workspace look like a mixture of two themes. The browser also advertised a fixed green theme color. | Applied the selected theme to the shell, sidebar, tab strip, editor, widgets, borders and browser chrome. |
| Layout and typography | A tall header, prominent serif brand, widely spaced controls and monospaced tabs and status text competed with the document. | Used a compact title bar, a centered command control, framed side and editor areas, connected tabs and system UI type. Source text and diffs retain monospace type. |
| Activity bar and tools | Explorer, Search, Source Control, Comments, sign-out, split, close and add actions used characters whose shape varied by font. Settings looked like a primary action. | Used Microsoft’s Codicons, including a settings gear. Icon-only buttons have action names and tooltips. The selected activity has a themed background. |
| Explorer and tabs | A hand-typed Markdown badge appeared only in Explorer. File and folder creation used text buttons, and every row permanently displayed a red Delete action. | Used the Seti Markdown symbol with separate light and dark colors in the tree, tabs and Git file rows. Added Codicon file actions and disclosure chevrons. Delete appears on row hover or keyboard focus and stays visible for touch. |
| Source editor | Light mode used CodeMirror’s fallback highlighting. Dark mode had a separate pastel palette. The gutter, active line, selection, fold markers and Find panel did not match the workbench. | Applied theme-specific Markdown syntax, editor foreground, line numbers, current line, cursor, selection and match colors. Find opens above the document with themed controls. |
| Edit, Preview and Columns | Serif headings, green links, quote bars and column borders carried the original palette into rendered documents. Mermaid used independent theme presets, and flowchart node labels disappeared during SVG sanitization. | Applied preview typography and theme colors to headings, links, tables, code, quotes, class controls and columns. Mermaid uses the active palette and SVG text labels. |
| Comments and collaboration | Quote cards and rendered participant carets used fixed greens. The same participant could have different colors in source and preview. | Discussion quotes follow the theme. Rendered carets use the participant color supplied to the collaborative source editor. |
| Source Control | Text symbols represented staging, unstaging and paired staging. Diff colors and the commit input had fixed colors. The status bar showed “Git” until Source Control opened. | Used labeled Codicons, themed commit controls and full-line diff colors. Diff metadata has its own styling. The status bar shows the current branch and opens Source Control. |
| Command palette, dialogs and notices | The palette was a centered form with no visible keyboard selection. Dialogs had green-tinted shadows and backdrops. Admin confirmations used browser dialogs. Notices used a fixed dark-green background. | Positioned the palette below the title bar with a visible result selection and arrow-key navigation. Dialogs and bottom-right notifications use theme surfaces. Destructive confirmations open with Cancel focused. |
| Sign-in, invitations and settings | The sign-in gradient, serif titles, generous form spacing and inconsistent fields gave these screens a separate appearance. | Applied the same typography, input, button, focus and navigation styles to sign-in, invitations, passwords, account and admin settings, and access and error screens. |
| Narrow screens | A permanent sidebar and wrapping title bar left little usable editor width. | At phone widths the workspace starts with the sidebar closed. The activity bar opens it over the editor and selecting a file dismisses it. Split panes stack vertically. |

The existing sun/moon control keeps its glyphs, 34 × 34 px square, original foreground, border, hover and focus colors, accessible labels, and saved preference. It remains in the workspace toolbar and on the sign-in and invitation screens.

## Color and icon references

| Sampled color | Light 2026 | Dark 2026 |
| --- | --- | --- |
| Workbench shell | `#FAFAFD` | `#191A1B` |
| Editor background | `#FFFFFF` | `#121314` |
| Editor text | `#202020` | `#BBBEBF` |
| Connected tab strip | `#F0F0F3` | `#202122` |
| Primary button | `#0069CC` | `#297AA0` |
| Markdown heading | `#0550AE` | `#79C0FF` |
| Seti Markdown file icon | `#498BA7` | `#519ABA` |

Workbench colors were sampled from the running web client. Syntax colors come from Microsoft’s bundled themes. Product icons are Microsoft Codicons (CC BY 4.0). The Markdown file glyph is from Jesse Weed’s Seti UI (MIT), with colors from VS Code’s Seti mapping. [Light theme](https://github.com/microsoft/vscode/blob/main/extensions/theme-defaults/themes/2026-light.json) · [Dark theme](https://github.com/microsoft/vscode/blob/main/extensions/theme-defaults/themes/2026-dark.json) · [Codicons](https://github.com/microsoft/vscode-codicons) · [Seti glyph](https://github.com/jesseweed/seti-ui/blob/master/icons/markdown.svg) · [VS Code file-icon mapping](https://github.com/microsoft/vscode/blob/main/extensions/theme-seti/icons/vs-seti-icon-theme.json)

## Verification

- Built the web client with TypeScript and Vite. Compared computed editor, shell and heading colors and checked that the icon font loaded.
- Exercised Explorer, Search, Comments, Source Control, all four Markdown modes, split view, Find, the command palette and dialogs against an isolated local workspace in both themes.
- Inspected sign-in, email-code entry, invitations, initial-password setup, all three settings sections, and empty and unavailable states. Local response fixtures supplied conflict, access-management and error states.
- Checked desktop at 1280 × 800 and phone layout at 390 × 844. Confirmed theme switching and persistence across reloads, file selection with the mobile sidebar, and keyboard selection in the command palette.
