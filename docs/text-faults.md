# Text faults

The drawing code notes a fault at the moment it draws a text. The scene lists the faults of every surface on screen as `text_faults`, each with the surface, the text and the fault. `scripts/visual-tests` fails on any captured screen with a fault.

- `missing`: the font and the symbol tables have nothing for a character. Characters with no ink of their own (controls, zero-width marks, emoji selectors) are not missing.
- `cut`: ink that was not drawn. A text is drawn inside a box and onto a surface; ink of 16 out of 255 or more that falls outside either was lost. Ink that is drawn is never cut, so there is no allowance for overhang. Text shortened with "…" is not cut. A text that scrolls is judged in its own coordinates, so a chip that is partly outside the bar while it moves is not cut.
- `hidden`: a status that the bar was asked to show (the chips from the first indicator on, and the corner readings) is not drawn, or shows nothing but an ellipsis, or has only blank glyphs. Window chips may be left out.
- `edge`: ink touches the outermost column of a surface (and, outside the bar, the outermost row). A caption in a tile of the settings pages must leave at least one clear pixel inside the border, including at rounded corners. The tiles of the speech test and the launcher are not judged against their border. The bar judges columns only, and only where the text is not scrolled.
- `overlap`: a solid pixel (128 of 255 or more) of one character lies on a solid pixel of the one before it, or a key symbol starts under the ink before it. Kerning and side bearing leave the solid pixels apart, so they pass. In a tile of the settings pages, a solid pixel of one caption also may not touch a solid pixel of another caption. A combining mark, which has no advance of its own, sits on its base by design and is not compared.
- `bare`: on the choice screen (the question, its answers and the list), a solid pixel of a text lies where nothing opaque (128 of 255 or more) was painted before it, so the window under the question decides whether it can be read.
- `unjudged`: a surface is on screen and has never begun a judged drawing. A text buffer cannot be made without one, so this means the screen has no buffer for it yet. The ticker is listed only while the bar draws it.

Ink fainter than 16 out of 255 is anti-aliasing fringe and counts as nothing. A surface keeps the faults of its last drawing, and the scene lists only the surfaces that are open.

## Structure

- Every text is drawn through a `Surface`; there is no unnamed surface and the scene lists all of them.
- `glyph_ink` is the only module that rasterises a font or looks a glyph bitmap up, and it notes a missing character itself. The tables behind it (`pictograms`, `key_symbols`) are private to the crate. `clippy.toml` forbids the underlying calls elsewhere.
- The only way to make a text buffer is `screen_buffer::text(&Judged, ..)`, and the only way to a `Judged` is `Sheet::finish`. A `Sheet` starts blank and starts the judging of its surface, so pixels from elsewhere cannot become one. The canvases of the settings, the bar and the on-screen keyboard all draw on a sheet. `screen_buffer::picture` takes an image, which a canvas does not give.
- Reading a buffer back with `MemoryRenderBuffer::render` stays allowed, because many tests read pixels that way and a lint cannot tell a read from a write.
- The judge keeps the solid pixels of the last two characters and compares them only when their boxes meet, so a redraw costs a push per solid pixel and a small mask for the few pairs that touch.
