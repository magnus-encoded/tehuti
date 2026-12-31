# Text faults

The drawing code notes a fault at the moment it draws a text. The scene lists the faults of every surface on screen as `text_faults`, each with the surface, the text and the fault. `scripts/visual-tests` fails on any captured screen with a fault.

- `missing`: the font and the symbol tables have nothing for a character. Characters with no ink of their own (controls, zero-width marks, emoji selectors) are not missing.
- `cut`: ink that was not drawn. A text is drawn inside a box and onto a surface; ink of 16 out of 255 or more that falls outside either was lost. Ink that is drawn is never cut, so there is no allowance for overhang. Text shortened with "…" is not cut. A text that scrolls is judged in its own coordinates, so a chip that is partly outside the bar while it moves is not cut.
- `hidden`: a status that the bar was asked to show (the chips from the first indicator on, and the corner readings) is not drawn, or shows nothing but an ellipsis, or has only blank glyphs. Window chips may be left out.
- `edge`: ink touches the outermost column of a surface (and, outside the bar, the outermost row). The bar judges columns only, and only where the text is not scrolled.
- `overlap`: a solid pixel (128 of 255 or more) of one character lies on a solid pixel of the one before it, or a key symbol starts under the ink before it. Kerning and side bearing leave the solid pixels apart, so they pass.
- `unjudged`: a buffer was made for a surface that never began a judged drawing.

Ink fainter than 16 out of 255 is anti-aliasing fringe and counts as nothing. A surface keeps the faults of its last drawing, and the scene lists only the surfaces that are open.

## Structure

- Every text is drawn through a `Surface`; there is no unnamed surface and the scene lists all of them.
- `glyph_ink` is the only module that rasterises a font or looks a bitmap glyph up, and it notes a missing character itself. `clippy.toml` forbids the underlying calls elsewhere.
- `screen_buffer` is the only module that makes a buffer from pixels. `screen_buffer::text` names the surface; `screen_buffer::picture` is for pictures that carry no text.
