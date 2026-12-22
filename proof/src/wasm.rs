//! Canonical encodings for this small Wasm profile. No optimizer, custom
//! sections, imports, memory, indirect calls or unchecked extra exports.
use super::{Graph, Op, Ty};

fn nat(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn constant(out: &mut Vec<u8>, mut n: i64) {
    out.push(0x42);
    while !(-64..64).contains(&n) {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8 & 127);
}
fn get(out: &mut Vec<u8>, id: usize) {
    out.push(0x20);
    nat(out, id);
}
fn block(out: &mut Vec<u8>, data: &[u8]) {
    nat(out, data.len());
    out.extend(data);
}
fn instruction(out: &mut Vec<u8>, op: Op) {
    match op {
        Op::Input => unreachable!(),
        Op::Literal(n) => constant(out, n),
        Op::Not(a) => {
            get(out, a);
            out.extend([0x50, 0xad]);
        }
        Op::Select(g, a, b) => {
            get(out, a);
            get(out, b);
            get(out, g);
            out.extend([0xa7, 0x1b]);
        }
        Op::Binary(name, a, b) => {
            get(out, a);
            get(out, b);
            match name {
                "+" => out.push(0x7c),
                "-" => out.push(0x7d),
                "*" => out.push(0x7e),
                "&&" => out.push(0x83),
                "||" => out.push(0x84),
                "/" => {
                    // floor = truncating quotient - (signed remainder < 0)
                    out.push(0x7f);
                    get(out, a);
                    get(out, b);
                    out.push(0x81);
                    constant(out, 0);
                    out.extend([0x53, 0xad, 0x7d]);
                }
                _ => out.extend([
                    match name {
                        "==" => 0x51,
                        "!=" => 0x52,
                        "<" => 0x53,
                        ">" => 0x55,
                        "<=" => 0x57,
                        ">=" => 0x59,
                        _ => unreachable!(),
                    },
                    0xad,
                ]),
            }
        }
    }
}

pub(super) fn expected(g: &Graph, validation: &[bool]) -> Vec<u8> {
    let results = 1 + 2 * g.slots.len();
    let mut m = b"\0asm\x01\0\0\0".to_vec();
    let mut types = vec![1, 0x60, g.inputs as u8];
    types.extend(std::iter::repeat_n(0x7e, g.inputs));
    types.push(results as u8);
    types.extend(std::iter::repeat_n(0x7e, results));
    m.push(1);
    block(&mut m, &types);
    m.extend([3, 2, 1, 0, 7]);
    block(&mut m, b"\x01\x08evaluate\0\0");
    let mut body = vec![1];
    nat(&mut body, g.code.len() - g.inputs);
    body.push(0x7e);
    let reject = |body: &mut Vec<u8>| {
        body.extend([0x45, 0x04, 0x40]);
        for _ in 0..results {
            constant(body, 0);
        }
        body.extend([0x0f, 0x0b]);
    };
    if g.code[..g.inputs].iter().any(|&(ty, _)| ty == Ty::Bool) {
        body.extend([0x41, 1]);
        for (id, &(ty, _)) in g.code[..g.inputs].iter().enumerate() {
            if ty == Ty::Bool {
                get(&mut body, id);
                constant(&mut body, 1);
                body.extend([0x58, 0x71]);
            }
        }
        reject(&mut body);
    }
    for phase in [true, false] {
        for (id, &(_, op)) in g.code.iter().enumerate().skip(g.inputs) {
            if validation[id] != phase {
                continue;
            }
            instruction(&mut body, op);
            body.push(0x21);
            nat(&mut body, id);
        }
        if phase {
            body.extend([0x41, 1]);
            for &a in &g.assumptions {
                get(&mut body, a);
                body.extend([0xa7, 0x71]);
            }
            reject(&mut body);
        }
    }
    constant(&mut body, 1);
    for &(guard, value) in &g.slots {
        if let Some(i) = guard {
            get(&mut body, i);
        } else {
            constant(&mut body, 1);
        }
        get(&mut body, value);
    }
    body.push(0x0b);
    let mut code = vec![1];
    block(&mut code, &body);
    m.push(10);
    block(&mut m, &code);
    m
}
