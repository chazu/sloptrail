export interface Critter {
  speak(): string;
}

export class Label {
  id: number = 0;
}

export class Pooch implements Critter {
  tag: Label = new Label();
  speak(): string {
    return ts_woof();
  }
}

export function ts_woof(): string {
  return "woof";
}

export function rescue(pet: Critter): Pooch {
  return new Pooch();
}
