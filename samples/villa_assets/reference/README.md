# The villa's references

Phase 71a. What the villa sample is modelled on, which source each part of it follows, and the
dimensions taken from each. **No image is committed here or anywhere in the repository**: the
model follows published architecture, and the frescoes, statues and ornament are made for the
sample rather than traced from anything.

Both buildings were designed by Andrea Palladio (1508–1580) and published by him in 1570, so the
designs are long out of copyright, which is why the model may follow La Rotonda closely. Modern
photographs of them are another matter and nothing was copied from any.

**How the sources were used.** This build was made without network access (the content rules for
Phase 71 allow nothing to be downloaded without the owner's approval), so every dimension below
comes from the published works as they are widely known, not from a fresh reading of a scan. The
proportions Palladio states in his text are firm; the figures marked *approximate* are this
sample's reading of the plates and should be checked against a facsimile before anyone treats
them as survey. The links are where a reader can check them.

## The unit

Palladio dimensions his Vicenza buildings in the **Vicentine foot**, about **0.357 m** (it varied a
little from town to town in the Veneto; 0.3566 m is the figure usually given for Vicenza). The
sample uses 0.357 m, as `VF` in `tools/blender_art/villa/lib.py`.

## La Rotonda: the first reference

Villa Almerico Capra, called **La Rotonda**, on a hill outside Vicenza; designed for Paolo
Almerico about 1566, unfinished at Palladio's death and completed by Vincenzo Scamozzi, who built
a lower, stepped dome than the hemisphere in Palladio's woodcut. Part of the UNESCO World
Heritage site *City of Vicenza and the Palladian Villas of the Veneto*.

| Source | Link | What it was used for |
|---|---|---|
| Andrea Palladio, *I quattro libri dell'architettura*, Venice, 1570, Book II, chapter 3: the text on the Rotonda and its woodcut plan, elevation and section | Any facsimile; for example the English translation by Robert Tavernor and Richard Schofield, *The Four Books on Architecture* (MIT Press, 1997), or Isaac Ware's of 1738 (Dover reprint, 1965) | The plan: a square block, four identical porticos, a round hall at the centre lit from above, the passages from each portico to the hall, the rooms closed round it. The section: the hall rising the full height of the house to the dome, the balcony round it. |
| The same, Book I, chapter 16 (the Ionic order) | as above | The column: nine diameters with base and capital, an Attic base half a diameter high, the shaft diminished by a sixth, the swell of the entasis, the Ionic capital with its volutes, bolsters and abacus. |
| UNESCO World Heritage Centre, *City of Vicenza and the Palladian Villas of the Veneto* (list entry 712) | https://whc.unesco.org/en/list/712 | That the building stands as described, on its hill with lawns round it, and the dome as Scamozzi built it. |
| Wikipedia, *Villa La Rotonda* | https://en.wikipedia.org/wiki/Villa_La_Rotonda | Cross-checking the history (commission, Scamozzi's dome) and the arrangement of the statues on the pediments and the stair walls. |

### Dimensions taken

| Dimension | Value | In metres | From |
|---|---|---|---|
| The round hall's diameter | 30 feet | 10.71 | Palladio's text and plan; the one figure every account repeats |
| The square block, without the porticos | 66 feet, *approximate* | 23.56 | The plan's proportions to the hall |
| The podium (the basement storey) | 10 feet, *approximate* | 3.57 | The elevation: the porticos stand a storey above the ground, reached by a flight of steps |
| Ionic column, lower diameter | 2½ feet, *approximate* | 0.89 | Chosen with the order's nine diameters so the entablature meets the block's cornice |
| Ionic column, base to abacus | nine diameters | 8.03 | Book I, chapter 16 |
| Columns per portico | six across the front | — | The elevation: hexastyle, with the outer columns returned along the sides |
| Middle intercolumniation | wider than the others | 3.8 / 2.9 m axis to axis | Book I's eustyle, the middle bay opened for the door |
| Entablature | about a fifth of the column | 1.8 m | Book I, chapter 16 |
| Pediment | statues at the apex and both corners | — | The elevation; the statues are simplified figures made for the sample |
| Flight of steps | the width of the portico between walls | 12.4 m wide, 21 risers of 0.17 m | The elevation; the rise follows from the podium |
| Hall: walls to the balcony | *approximate* | 8.6 m | The section, which carries a balcony round the hall at the upper floor |
| Hall: dome springing and oculus | *approximate* | 11.0 m; oculus 1.8 m across | The section |
| Outer dome | Scamozzi's lower dome on stepped rings, with a lantern | apex about 17.8 m | The building as built, not the woodcut |

## Villa Emo: the second reference

**Villa Emo** at Fanzolo di Vedelago, near Treviso, built for Leonardo Emo around 1559 and
published in the same Book II: a central block with a plain loggia of four Tuscan columns under a
pediment, reached by a long, gentle ramp, between long arcaded farm wings (*barchesse*); its rooms
were frescoed by Giovanni Battista Zelotti.

| Source | Link | What it was used for |
|---|---|---|
| *I quattro libri*, Book II, among the villas of the Venetian mainland, on Villa Emo | as above | How plainly Palladio could build: the sample keeps La Rotonda's Ionic order and does not borrow the Tuscan, but its plastered walls, plain window surrounds with small cornices on consoles, and closed shutters are the farmhouse manner Emo shows. |
| Wikipedia, *Villa Emo* | https://en.wikipedia.org/wiki/Villa_Emo | The fresco scheme as a type: painted architecture -- feigned pilasters, a marbled dado, a frieze of garlands -- framing landscapes as if seen through openings in the wall. The hall's painted walls in `textures/fresco_wall_albedo.png` are that type, painted by `tools/blender_art/villa/textures.py`; no figure, landscape or motif of Zelotti's is copied. |

## What was made rather than followed

- **The frescoes.** The hall's walls and dome are painted procedurally (`textures.py`): feigned
  Ionic pilasters, a landscape with cypresses and a villa on a hill, a garland frieze, painted
  coffers and a sky with clouds towards the oculus. The real hall's frescoes are not reproduced.
- **The statues.** Three draped standing figures, modelled as clay sketches out of metaballs
  (`statues.py`). La Rotonda's statues are named figures by known sculptors; these are not them.
- **The garden.** The paved terrace, its low wall, the gravel walks and the rows of cypress are a
  plausible setting for the sample, not a survey of the villa's grounds.
- **The interiors beyond the hall.** Only the south passage and the hall are built, because those
  are what the tour sees; every other door is shut.
