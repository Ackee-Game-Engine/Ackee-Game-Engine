"""The showcase's quest log, in Python: a landline serverlet OrchestrateLang starts and calls."""

from orchestratelang import landline


class Quests(landline.Serverlet):
    def __init__(self):
        self.completed = 0

    def complete(self, pulses: int) -> int:
        """Completes a quest every third pulse and shows the total on the status line."""
        if pulses % 3 == 0:
            self.completed += 1
            self.host.engine.set_status(f"Quests completed: {self.completed}")
        return self.completed


landline.serve(Quests)
