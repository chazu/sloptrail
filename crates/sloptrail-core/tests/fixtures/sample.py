class Creature:
    def speak(self) -> str:
        return "..."


class Pup(Creature):
    def speak(self) -> str:
        return py_bark()


def py_bark() -> str:
    return "woof"


def adopt(pet: Creature) -> Pup:
    return Pup()
