# Command palette

Click **Commands** in the toolbar, or press **Cmd+K** on macOS or **Ctrl+K** on Linux and Windows.
You can also use **Cmd+Shift+P** or **Ctrl+Shift+P**.
Type a command, check the result, and press **Enter** to run the first button.
Use the arrow keys to choose a different result or **Esc** to cancel.

## Find a command

Type `?` for a list of categories available in this view.
Try `? File`, `? Glyph`, or `? Tools` to see actions and their keyboard shortcuts.
When a category spans multiple pages, append a page number as in `? Path 2`.
Type `? Examples` for sample commands with arguments.
For help with one operation, try `? Width`, `? LSB` or `? Move`.
These help pages are read-only.
Select the search text and replace it with the command you want to run.

The index follows the editor’s menu and shortcut table.
It changes with the document, view and selection.
It does not list every canvas gesture or inspector setting.

## Work in font units

| Command | Result |
| --- | --- |
| `Open glyph A` | Open or switch to the named glyph’s tab. Names are case-sensitive. |
| `Show proof HHOHOOH` | Open the Text proof with a custom sample. |
| `Width 560` | Set the advance width. |
| `LSB 60` | Shift the ink to set the left sidebearing, keeping the advance fixed. |
| `RSB 40` | Set the right sidebearing by changing the advance, keeping the ink fixed. |
| `Move 12 -4` | Move the selection 12 units right and 4 down. |
| `Move selection up 10` | Move selected points, anchors or a component. Directions include left, right, up and down. |
| `Set X 120` or `Set Y 700` | Position the selected points using the current reference in Coordinates. |

The longer forms `Set advance width 560`, `Set left sidebearing 60` and `Set right sidebearing 40` work too.
To set both sidebearings, set the left one first.
Open a glyph on an editable master for metric and selection commands.
Each edit uses the editor’s normal Undo history.
The palette does not save these changes automatically.

## Working with a screen assistant

Try this instruction with a scratch font containing a capital H.

> Click Commands in the Runebender toolbar and type ? to see available commands.
> Replace the search text with Open glyph H and press Enter.
> Reopen the palette and type Width 600.
> Read the current and proposed widths to me and wait before pressing Enter.
