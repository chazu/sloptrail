pub trait Barker {
    fn speak(&self) -> String;
}

pub trait NamedBarker: Barker {
    fn name(&self) -> String;
}

pub struct Hound {
    pub collar: Collar,
}

pub struct Collar {
    pub id: u32,
}

impl Barker for Hound {
    fn speak(&self) -> String {
        rust_greet()
    }
}

pub fn rust_greet() -> String {
    String::from("woof")
}

pub fn make_hound(collar: Collar) -> Hound {
    Hound { collar }
}
