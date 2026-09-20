"""Vault Run's quest rules, in Python: a landline serverlet OrchestrateLang starts and calls.

Python is here for the part most likely to change -- what counts as a quest, and what the
player is told about it. A landline runs out of process, so this file can be rewritten and
the game restarted without rebuilding a single line of the Rust, C or C++ beside it.
"""

from orchestratelang import landline


class Quests(landline.Serverlet):
    """Completes a quest whenever a vault has been opened a multiple of three times."""

    def __init__(self):
        self.completed = 0

    def opened(self, vault: int, times: int, leader: int, best: int) -> int:
        if times % 3 == 0:
            self.completed += 1
        self.host.engine.set_status(
            f"vault {vault} opened {times}x | leader {leader} at {best} | quests {self.completed}"
        )
        return self.completed


landline.serve(Quests)
