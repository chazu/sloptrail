class Mastiff {
public:
    int weight;
};

class Terrier : public Mastiff {
public:
    Mastiff parent;
};

Terrier breed(Mastiff m) {
    return Terrier();
}
