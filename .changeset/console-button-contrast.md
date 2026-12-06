---
'nostream': patch
---

fix(admin): give the console's primary buttons dark text so they meet WCAG AA contrast

The admin console's login, settings Apply and notifications Save buttons painted white text on the pink fill: 3.50:1, and 3.07:1 on hover, below the 4.5:1 WCAG 2.1 AA asks for normal text (the labels are 10.8–12.3 px). They now use the console's `--bg` (`#08080a`) for the text: 5.72:1, and 6.53:1 on hover. A unit test reads the token block and the button rules from `dashboard.css` and checks both states.
