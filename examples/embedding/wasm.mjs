// Local trusted host for the Rust example compiled to wasm32-unknown-unknown.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const file = process.argv[2] ?? 'compiler/target/wasm32-unknown-unknown/release/examples/embed.wasm';
const module = new WebAssembly.Module(readFileSync(file));
assert.deepEqual(WebAssembly.Module.imports(module), [
  { module: 'host', name: 'solve', kind: 'function' }
]);

function demo(solver) {
  const instance = new WebAssembly.Instance(module, {
    host: {
      solve(input, length, output, capacity) {
        const { buffer } = instance.exports.memory;
        const query = new Uint8Array(buffer, input, length);
        const reply = solver(query);
        if (!reply?.length || reply.length > capacity) return 0;
        new Uint8Array(buffer, output, capacity).set(reply);
        return reply.length;
      }
    }
  });
  return instance.exports.check_demo();
}

assert.equal(demo(() => undefined), -1);
assert.equal(demo(() => Buffer.from('unknown\n')), -1);
const mask = demo(input => {
  const result = spawnSync(process.env.RASPEL_Z3 || 'z3', ['-in', '-smt2'],
                           { input, timeout: 15000, maxBuffer: 65536 });
  if (result.error) throw result.error;
  if (result.status !== 0 || result.stderr.length) return;
  return result.stdout;
});
assert.equal(mask, 0b011, 'expected both separate proofs to pass and the joint proof to fail');
console.log('Wasm | App A verified | App B verified | Together denied | Missing solver refused');
