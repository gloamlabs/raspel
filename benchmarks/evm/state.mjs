// Offline creation and calls through EthereumJS. Caller identities are
// supplied directly to runCall. No keys, transaction signing or RPC.
import { createEVM } from '@ethereumjs/evm';
import { createAccount, createAddressFromBigInt } from '@ethereumjs/util';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const compiler = process.env.RASPELC || 'compiler/target/release/raspelc';
const max = (1n << 64n) - 1n;
const scale = 10n ** 18n;
const word = n => Buffer.from(BigInt(n).toString(16).padStart(64, '0'), 'hex');
const encode = (...values) => Buffer.concat(values.map(word));
const owner = createAddressFromBigInt((1n << 159n) + 0x12345678n);
const other = createAddressFromBigInt(0x12345678n);
const vm = await createEVM();
const gasLimit = 12_000_000n;
await vm.stateManager.putAccount(owner, createAccount({ balance: 100n }));
const dir = mkdtempSync(join(tmpdir(), 'raspel-evm-state-'));
let accepted = 0;
let reverted = 0;

function fixture(name, source) {
  const path = join(dir, name + '.ras');
  writeFileSync(path, source);
  return path;
}

// runCall covers a single message. Clear transaction-local storage costs
// and warm accesses between calls while preserving committed account state.
async function message(options) {
  const result = await vm.runCall({ gasLimit, ...options });
  await vm.journal.cleanup();
  vm.stateManager.originalStorageCache.clear();
  return result;
}

async function deploy(name, source, fields) {
  const out = join(dir, name + '.bin');
  execFileSync(compiler, ['state', 'evm', source, '-o', out]);
  const data = readFileSync(out);
  const create = value => message({ caller: owner, origin: other, data, value });
  const paid = await create(1n);
  assert.equal(paid.execResult.exceptionError?.error, 'revert', 'payable constructor');
  assert.equal(paid.execResult.returnValue.length, 0);
  const { createdAddress: to, execResult } = await create(0n);
  assert.equal(execResult.exceptionError, undefined, name + ' deployment');
  assert.ok(to);
  const code = await vm.stateManager.getCode(to);
  assert.ok(code.length > 0 && code.length <= 24_576);
  assert.deepEqual(Buffer.from(code), Buffer.from(execResult.returnValue));
  console.log(name + ' deployed locally (' + data.length + ' creation, ' + code.length + ' runtime bytes)');

  let state = Array(fields).fill(0n);
  async function checkStorage(label) {
    const expected = [...state, BigInt(owner.toString())];
    for (const [slot, value] of expected.entries()) {
      const raw = await vm.stateManager.getStorage(to, word(slot));
      const actual = raw.length ? BigInt('0x' + Buffer.from(raw).toString('hex')) : 0n;
      assert.equal(actual, value, label + ' storage slot ' + slot);
    }
    assert.equal((await vm.stateManager.getAccount(to)).balance, 0n);
  }
  await checkStorage(name + ' initialization');
  return async (label, data, result, caller = owner, value = 0n) => {
    // Different origin and caller catches accidental use of ORIGIN for authorization.
    const origin = caller === owner ? other : owner;
    const call = await message({ caller, origin, to, data, value });
    const { exceptionError, returnValue } = call.execResult;
    const context = name + ' ' + label;
    if (result === null) {
      assert.equal(exceptionError?.error, 'revert', context);
      assert.equal(returnValue.length, 0, context);
      reverted++;
    } else {
      assert.equal(exceptionError, undefined, context);
      assert.equal(result.length, fields);
      assert.deepEqual(Buffer.from(returnValue), encode(...result), context);
      state = result;
      accepted++;
    }
    await checkStorage(context);
  };
}

async function deposits() {
  const call = await deploy('deposit', 'examples/finance/deposit.ras', 2);
  const good = encode(7n, 100n);
  await call('first', good, [7n, 1n]);
  await call('again', good, [14n, 2n]);
  await call('unauthorized', good, null, other);
  await call('nonzero value', good, null, owner, 1n);
  await call('zero amount', encode(0n, max), null);
  await call('over limit', encode(1n, 14n), null);
  for (const data of [
    Buffer.alloc(0), good.subarray(0, -1), Buffer.concat([good, Buffer.alloc(1)]),
    Buffer.concat([Buffer.alloc(4), good]), Buffer.concat([good, word(0n)]),
    encode(max + 2n, 100n), encode(1n, (1n << 255n) + 100n),
  ]) await call('malformed ABI ' + data.toString('hex'), data, null);
  await call('exact limit', encode(max - 14n, max), [max, 3n]);
  await call('overflow', encode(1n, max), null);
}

const math = `
public input op: U64;
public input a: U64;
public input b: U64;
public input d: U64;
public account out mut owned signer { count: U64; result: U64; }
out.count = out.count + 1;
if op == 0 { out.result = muldiv(a, b, d); }
else if op == 1 { out.result = muldiv_up(a, b, d); }
else if op == 2 { out.result = muldiv_strict(a, b, d); }
else if op == 3 { out.result = pow_scaled(a, b); }
else if op == 4 { out.result = a - b; }
else if op == 5 { out.result = a * b; }
else if op == 6 { out.result = a / b; }
else { require op == 7; out.result = a % b; }
`;

async function arithmetic() {
  const call = await deploy('arithmetic', fixture('math', math), 2);
  let count = 0n;
  const check = async (op, a, b, d, answer) => {
    const result = answer === null || answer < 0n || answer > max ? null : [++count, answer];
    await call([op, a, b, d].join(','), encode(op, a, b, d), result);
  };
  for (const [a, b, d] of [
    [0n, 2n, 1n], [3n, 5n, 2n], [max, max, max], [max, max, max - 1n],
    [1n << 63n, 2n, 1n], [max - 1n, max - 1n, max - 2n], [1n, 1n, 0n],
  ]) {
    const p = a * b;
    await check(0, a, b, d, d ? p / d : null);
    await check(1, a, b, d, d ? (p + d - 1n) / d : null);
    await check(2, a, b, d, p && d ? (p - 1n) / d : null);
  }
  for (const a of [0n, 1n, scale / 3n, scale - 1n, scale, scale + 1n]) {
    for (const b of [0n, 1n, 2n, 3n, 42n, 65535n, 65536n]) {
      let factor = a;
      let result = scale;
      for (let i = 0n; i < 16n; i++) {
        if (b & (1n << i)) result = result * factor / scale;
        factor = factor * factor / scale;
      }
      await check(3, a, b, 0n, a <= scale && b <= 65535n ? result : null);
    }
  }
  for (const [a, b] of [[1n, 2n], [7n, 3n], [max, 2n], [max, 0n]]) {
    await check(4, a, b, 0n, a - b);
    await check(5, a, b, 0n, a * b);
    await check(6, a, b, 0n, b ? a / b : null);
    await check(7, a, b, 0n, b ? a % b : null);
  }
  await check(8, 1n, 2n, 0n, null);
  await check(4, 7n, 1n, max + 1n, null); // noncanonical unused input
  await check(4, 7n, 1n, 0n, 6n); // previous rejected increments rolled back
}

async function replay(call, corpus) {
  const samples = Number(process.env.FINANCE_SAMPLES ?? 32);
  assert.ok(Number.isInteger(samples) && samples >= 1 && samples <= 10_000);
  for (const [file, digest] of [
    ['full.csv', '12f6deb263de36b2832c680dd93c91c6ef630eb840701dd64e9e162fc0191c0a'],
    ['bad.csv', 'f9fd103abda75faf08f4ba6de2e7fb02e1c1033acec9e239581b7ce272df98a4'],
  ]) {
    const bytes = readFileSync(join(corpus, file));
    assert.equal(createHash('sha256').update(bytes).digest('hex'), digest, file);
    const lines = bytes.toString('utf8').trimEnd().split('\n');
    assert.equal(lines.length, 140_000);
    for (let op = 1; op <= 14; op++) {
      for (let i = 0; i < samples; i++) {
        const row = lines[(op - 1) * 10_000 + i].split(',').map(BigInt);
        assert.equal(row[0], BigInt(i));
        assert.equal(row[1], BigInt(op));
        const result = file === 'full.csv' ? row.slice(11) : null;
        await call([file, op, i].join('/'), encode(...row.slice(1, 11)), result);
      }
    }
    console.log(file + ' matched ' + (samples * 14) + ' cases');
  }
}

// Compare each sequential call against the independent Rust U64 interpreter.
// Keep the prior state across successful and rejected calls.
async function differential(name, program, rows) {
  const path = fixture(name, program);
  const call = await deploy(name, path, 2);
  let prior = [0n, 0n];
  for (const args of rows) {
    const expected = spawnSync(compiler, ['state', 'eval', path], {
      encoding: 'utf8', input: [...args, ...prior].join(' '), timeout: 10000,
    });
    assert.ok(expected.status === 0 || expected.status === 1, expected.stderr);
    const next = expected.status === 0 ? expected.stdout.trim().split(/\s+/).map(BigInt) : null;
    await call(args.join(','), encode(...args), next);
    if (next) prior = next;
  }
  return call;
}

async function optimizedState() {
  const account = 'public account out mut owned signer { x: U64; y: U64; }';
  const inputs = n => Array.from({ length: n }, (_, i) => 'public input a' + i + ': U64;').join('\n');
  // Around the DUP16/SWAP16 boundary, with a spill that is both read and
  // updated inside a nested branch. The last input is outside the cache.
  for (const n of [14, 15, 16, 17, 32]) {
    const declarations = Array.from({ length: n }, (_, i) =>
      'var v' + i + ' = a' + i + ';').join('\n');
    const program = `${inputs(n)}
      ${account}
      ${declarations}
      if a0 > 0 {
          let bias = a${n - 1} + out.y;
          if a1 == 1 { v0 = muldiv_up(v0, v1, bias); }
          else { v0 = v0 + bias; }
          v1 = v1 + v0;
      } else {
          let prior = out.x;
          v0 = prior + v${n - 1};
      }
      out.x = v0 + v1;
      out.y = v${n - 1};
    `;
    const rows = [[3n, 1n, 0n], [3n, 1n, 2n], [0n, 5n, 10n], [max, 2n, 1n],
      [5n, 3n, 1n], [0n, 1n, 0n], [max, 1n, 1n]].map(([x, y, last]) =>
      [x, y, ...Array.from({ length: n - 3 }, (_, i) => BigInt(i + 11)), last]);
    const call = await differential('locals-' + n, program, rows);
    for (let i = 0; i < n; i++) {
      const bad = Array(n).fill(0n);
      bad[i] = max + 1n;
      await call('invalid input ' + i, encode(...bad), null);
    }
  }
  // An arithmetic guard can fail even when the expression would return a
  // constant. A narrow range in one arm may not escape the join.
  const program = `${inputs(3)}
    ${account}
    var amount = a1;
    if a0 == 0 {
        require amount <= 3;
        amount = amount * 2;
        out.x = amount;
    } else {
        if a0 == 1 { amount = out.x; }
        if a0 == 2 { require (a1 + 1) * 0 == 0; }
        if a0 == 3 { out.x = 0 / a2; }
        if a0 == 4 { out.x = muldiv_strict(0, a2, 1); }
    }
    out.y = amount + a2;
    if a2 == 1 {
        let t = out.y;
        if t > 0 { out.x = t - 1; } else { out.x = 0; }
    } else {
        if a1 == 2 { let t = a2; out.x = t; }
    }
  `;
  const rows = [];
  for (const mode of [0n, 1n, 2n, 3n, 4n, 5n]) {
    for (const amount of [0n, 2n, 3n, 4n, max - 1n, max]) {
      for (const x of [0n, 1n, 3n, max]) rows.push([mode, amount, x]);
    }
  }
  await differential('joins', program, rows);
  await differential('no-inputs', account + ' out.x = out.x + 1; out.y = 0;', [[], []]);
}

try {
  await optimizedState();
  await deposits();
  const fees = await deploy('fee bounds', 'examples/finance/fee_bounds.ras', 2);
  const cap = (1n << 40n) - 1n;
  await fees('rounding edge', encode(1400000n, max / 1400000n, max - 2499n, 1n),
             [18446744073709n, cap]);
  await fees('wide product', encode(1000000n, max, max, 48972n), [max, cap]);
  await fees('fee overflow', encode(1400000n, max, 0n, 1n), null);
  await fees('below cap', encode(1n, 1n, cap - 2501n, 1n), [1n, cap - 1n]);
  await fees('wrong sender', encode(1n, 1n, 0n, 1n), null, other);
  await arithmetic();
  const original = 'examples/finance/full.ras';
  const unsigned = join(dir, 'unsigned.bin');
  const build = spawnSync(compiler, ['state', 'evm', original, '-o', unsigned], { encoding: 'utf8' });
  assert.notEqual(build.status, 0);
  assert.match(build.stderr, /signer/);
  assert.ok(!existsSync(unsigned));
  const source = readFileSync(original, 'utf8').replace('mut owned {', 'mut owned signer {');
  const call = await deploy('finance', fixture('full', source), 6);
  await call('withdraw', encode(6, 2, 9, 11, 3, 6, 7, 0, 0, 0), [1n, 6n, 7n, 0n, 0n, 0n]);
  await call('invalid selector', encode(0, 2, 9, 11, 3, 6, 7, 0, 0, 0), null);
  if (process.env.FINANCE_CORPUS) await replay(call, process.env.FINANCE_CORPUS);
  const relay = await deploy('relay quota', 'examples/gloam/quota.ras', 2);
  await relay('first request', encode(0, 4), [1n, 4n]);
  await relay('stale sequence', encode(0, 4), null);
  await relay('wrong sender', encode(1, 6), null, other);
  await relay('above maximum', encode(1, 11), null);
  await relay('empty request', encode(1, 0), null);
  await relay('second request', encode(1, 6), [2n, 10n]);
  for (let i = 2n; i <= 100n; i++) {
    await relay('up to cap', encode(i, 10), [i + 1n, i * 10n]);
  }
  await relay('lifetime cap', encode(101, 1), null);
  console.log('EVM state passed ' + accepted + ' successful calls and ' + reverted + ' reverts.');
} finally {
  rmSync(dir, { recursive: true, force: true });
}
