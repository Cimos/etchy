# Comparing release zips

Status: draft, waiting for approval by the owner. Date: 2026-12-27.

## Why

The owner opens two release zips to see **the main differences in the Gerbers, and whether anything
is missing**. That does not work today. A release from Altium holds the same Gerbers once for each
variant, and often the board and its panel. etchy 0.6.0 puts all of them into one board. Of six real
release zips five fail to open, and the sixth takes up to 50 seconds.

## What the user gets

1. Two release zips open and are compared without a question, if there is one sensible pair.
2. The viewer always says which Gerbers it compared, and they can be changed.
3. A list says what one release has and the other does not.
4. etchy always starts in a small window, also when it is started with files.

```
rev-a.zip -> rev-b.zip
Comparing: single board, 65 x 25 mm (same in 5 folders)  [Change]      3 missing in new  [Show]

Missing in new                         Only in new
- Panel Gerbers, 366 x 191 mm          + Layer GM10
- BOM
- Schematic and assembly drawings
```

## Not in this step

- Cutting one board out of a panel. That is the second step, with a design of its own.
- What changed inside a BOM, a PDF or a 3D model. Only whether it is there.
- Zips in the command line tool, which takes folders. The browser build reads zips with one set, and
  for others names the sets and asks for one of them zipped alone.
- A release that is an unzipped folder.

**It would be a failure if** etchy compared two sets without saying which, put two sets together, or
said that nothing is missing when it did not look.

## How it works

### Finding the sets

A file is a Gerber, drill or placement file by its content, as today. Gerbers in one folder belong
together. Folders are one set if no layer is in two of them, so a zip with a folder for copper and
one for masks stays one board. Otherwise folders that are beside each other, and have no layer twice among them,
are one set (`v1/copper` with `v1/mask`), and every other folder is a set of its own. Drill and placement files
go with the Gerbers they are beside, as in `x/Gerber`, `x/NC Drill` and `x/Pick Place`. A drill file
that is beside none is named in a warning.

Two boards in one folder are not told apart, since a name is no proof. They load together as today, with a
warning that names the two files for the same layer.

Sets are the same if their layers and drills are, not counting what an export stamps on each file:
the date, the program, the comment lines and the ID in `TF.SameCoordinates`. If only placement files
differ, the sets are still different, and the choice names the variant. A set without placement files
is the same as one that has them, if all else agrees, and the one with them is used.

### Matching old with new

Each set has a size, from the corners of its layers as the check for the same board takes them, so
without drawings and placements. Two sets fit if that check, which etchy has today, lets them through.

Single boards are matched with single boards first. **If both releases have one and they do not fit,
the panels are not compared in their place without a word.** A message gives both sizes, and a button compares the panels.

| What fits | What happens |
|---|---|
| One pair | It is compared. |
| Several, of different sizes | The smallest is compared, which is the single board. The others are under Change. |
| Only panels, on both sides | They are compared, and the line says that they are panels. |
| Several of one size | The pair from folders with the same name. If that is not one pair, etchy asks. |
| None | Nothing is compared. The missing list is shown, and a message says why, with the sizes. |

The message for none: "These releases have no Gerbers that can be compared. Old has a single board, 65 x 25 mm,
and a panel, 366 x 191 mm. New has a panel, 366 x 275 mm. Export the single board of the new one to compare."

A set is called a panel if its folder or its file names say so, or if a smaller set in the same zip
has the same file names. Its size is always shown. If only one side is a release, the other is a
single set and the same table holds.

**A set that can't be read** does not stop the others. Its slot, the Change box and the missing list say
so, with the reason. If it could have been the better match, because its folder has the name of the one that
was compared or no other single board is there, the line beside "Comparing" says that too.

### Asking and changing

Change opens a box with the sets of both sides, each with its folder, size, number of Gerbers and
drill files, and in how many folders it is. The same box is the question when etchy has to ask. A
choice that does not fit is not offered for the set that is picked on the other side.

### The missing list

Every file of both zips is put into one of these groups, by its name and content: single-board Gerbers, panel
Gerbers, drill files of each, placement files, BOM, schematic, assembly drawing, fabrication
drawing, 3D model, design files, variants (the folders that hold a set), and all others by their
file ending. A group is listed if only one release has it, or if they have a different number of files in it:
"BOM: 5 in old, 4 in new". Variants are compared by the names of their folders, so one that is gone is named. The
names of the files are there on hover. Which file is which is not worked out, as names have revisions and dates. The
layers that only one of the compared sets has are listed too, though the layer list has them already.

If there is nothing to list, the line says "Same kinds and numbers of files", which is what was checked. The list is there for two zips only: a folder of
Gerbers is no release, and the line is then left out.

### The opening window

It is 720 x 400 and opens so in every case. It grows when there is something to compare. A slot
with a release shows its sets: "2 sets of Gerbers: 65 x 25 mm, 366 x 191 mm". All different sets are read in the background when the zip is
dropped, and kept, so that Compare is quick and the sizes are the real ones. "View alone" asks which set, if there are several.

Recent pairs keep the two zips, and are matched again. After a file change the same two folders
are compared again if they are still there, and otherwise it is matched again.

## Three mistakes in reading files, fixed with this

1. Altium's `.PCBDwf` drawing is taken for a placement file, since it has a list of parts in it. A file
   with more than 1 % control characters is no placement file.
2. Altium's placement reports are refused if they have a title above the header, or the layer and
   footprint after the position. The columns are then found by the header. A row that is not lined up is still an error.
3. Arcs from JLC's tool are refused, since start and end are up to 4 grid steps off. It cuts digits
   off where others round, which can come to 4.24 steps. The limit goes from 3 to 4.25 steps.

## Approaches

- **Ask each time.** Simple, but more clicks, and nobody hears that a BOM is missing.
- **Match, and list what is missing.** Chosen by the owner on 2026-12-27.
- **Compare every pair of sets.** Complete, but slow with large panels, and the main differences are lost in it.

## Limits

Those for zips stay: 100 MiB for a file, the total, and the number of entries. All sets are read once to
find the equal ones. From dropping the largest of the six zips to a slot that is ready should take under 15
seconds, and matching after Compare should not be noticed. Now that takes up to 50 seconds and then fails.

## How it is checked

- Small zips made in tests for every row of the table, for each group of the list, and for sets that differ in one flash.
- The six real zips, on the owner's computer only. None of their names or content goes into the repository.
- The opening window and the box are looked at on screen, with one and with ten sets.

## Left to the builder

The exact words on screen, the colours, where the line sits in the bar, and how the rough version that exists is reused.
