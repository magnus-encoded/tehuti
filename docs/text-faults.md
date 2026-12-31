# Text faults

The drawing code notes a fault at the moment it draws a text. The scene lists the faults of every surface on screen as `text_faults`, each with the surface, the text and the fault. `scripts/visual-tests` fails on any captured screen with a fault.

- `missing`: the font and the symbol tables have nothing for a character.
- `cut`: ink of a character falls outside the box the text was given, or off its surface. Text shortened with "…" is not cut. A text that scrolls is judged in its own coordinates, so a chip that is partly outside the bar while it moves is not cut.
- `hidden`: a status that the bar was asked to show (the chips from the first indicator on, and the corner readings) has no room and is not drawn. Window chips may be left out.
- `edge`: a character touches the outermost column of the bar or keyboard, or ink touches the outermost row or column of another surface.

Ink fainter than 16 out of 255 is anti-aliasing fringe and counts as nothing. A surface keeps the faults of its last drawing, and the scene lists only the surfaces that are open.
