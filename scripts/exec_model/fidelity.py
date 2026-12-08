"""What a prototype run is faithful to: today's prototype, or the engine's run of the same plan.

`PANDAS` prices a batch in pandas' bytes, places rows in lanes by a stand-in hash (crc32), numbers
a cluster's relations in the order it finds them and prices DPhyp's sets unrounded. `ENGINE` does
each as the engine does: `type_structural_size`'s widths, comet's murmur3, the seed tree's loader
ordinals, whole rows and bytes; and the empty case, where no batch is not an empty batch
(architecture.md, "The scheduling rule"). Every default run is `PANDAS`; `run.py --reference` is
`ENGINE`, and the reference (`testdata/reference/`) is held to the engine's goldens through it.
"""

from __future__ import annotations

from enum import Enum


class Fidelity(Enum):
    PANDAS = "pandas"
    ENGINE = "engine"
