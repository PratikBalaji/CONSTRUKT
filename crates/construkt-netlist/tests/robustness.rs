//! The readers must never panic, whatever text they are given.

use construkt_netlist::{parse_spice, parse_verilog};

const VERILOG: &str = "`define P
module top (input [3:0] a, output y); wire [1:0] n;
  (* keep *) cell #(.W(2)) u1 (.A(a[1:0]), .Y({n[0], 1'b1})), u2 (n, y);
  assign y = n[1]; always @(*) begin y = 1; end
`ifdef P
  buf \\esc[0]  (y, a[3]);
`endif
endmodule";

const SPICE: &str = ".subckt inv A Y VDD VSS
*.PININFO A:I Y:O
M1 Y A VDD VDD pfet w=1u
+ l=1u
X1 A Y / sub $ comment
.ends
V1 a 0 1.8
";

/// A small deterministic generator, so failures reproduce.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap()
    }
}

/// Characters that matter to the parsers, so mutations hit interesting
/// paths. The last two bytes are halves of a UTF-8 character, which leave
/// replacement characters and stray non-ASCII text behind.
const ALPHABET: &[u8] = b"`\\()[]{};:,.=+*$/'\"#\n abcAXM01xz_-\xC3\xA9";

fn mutate(rng: &mut Rng, seed: &str) -> String {
    let mut bytes = seed.as_bytes().to_vec();
    for _ in 0..=rng.below(8) {
        let i = rng.below(bytes.len().max(1));
        match rng.below(3) {
            0 if !bytes.is_empty() => {
                bytes.remove(i.min(bytes.len() - 1));
            }
            1 => bytes.insert(i.min(bytes.len()), ALPHABET[rng.below(ALPHABET.len())]),
            _ => {
                if let Some(b) = bytes.get_mut(i) {
                    *b = ALPHABET[rng.below(ALPHABET.len())];
                }
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn mutated_netlists_never_panic() {
    let mut rng = Rng(0x00C0_FFEE);
    for _ in 0..20_000 {
        let _ = parse_verilog(&mutate(&mut rng, VERILOG));
        let _ = parse_spice(&mutate(&mut rng, SPICE));
    }
}

#[test]
fn random_text_never_panics() {
    let mut rng = Rng(42);
    for _ in 0..5_000 {
        let len = rng.below(200);
        let text = (0..len)
            .map(|_| ALPHABET[rng.below(ALPHABET.len())])
            .collect::<Vec<u8>>();
        let text = String::from_utf8_lossy(&text);
        let _ = parse_verilog(&text);
        let _ = parse_spice(&text);
    }
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let deep = format!(
        "module m; c u (.A({}a{})); endmodule",
        "{".repeat(100_000),
        "}".repeat(100_000)
    );
    let n = parse_verilog(&deep).unwrap();
    assert_eq!(n.modules[0].instances[0].connections.len(), 0);
}
