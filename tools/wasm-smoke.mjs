// `wasm32-unknown-unknown` で組んだ `wasm_smoke` を Node で動かす。
//
//   cargo build -p hayate-kumihan-render-tiny-skia --example wasm_smoke --target wasm32-unknown-unknown
//   node tools/wasm-smoke.mjs target/wasm32-unknown-unknown/debug/examples/wasm_smoke.wasm
//
// JavaScript 側の関数は 1 つも渡さない。取り込みがあるモジュールは、呼ばれた所で失敗にする。
import fs from "node:fs";

const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
const imports = WebAssembly.Module.imports(module);
console.log(`imports: ${imports.length}`);

let failed = false;
// 0 は指定なし。4 は、スレッドを作れない所へ複数のスレッドを指定した場合。
for (const threads of [0, 4]) {
  const stubs = {};
  for (const { module: from, name } of imports) {
    (stubs[from] ??= {})[name] = () => {
      throw new Error(`called the import ${from}.${name}`);
    };
  }
  // 途中で失敗したモジュールは状態が残るので、呼ぶごとに作り直す。
  const { exports } = await WebAssembly.instantiate(module, stubs);
  const message = () =>
    new TextDecoder().decode(
      new Uint8Array(exports.memory.buffer, exports.message_ptr(), exports.message_len()),
    );
  const started = Date.now();
  try {
    const ok = exports.run(threads) === 1;
    console.log(`threads=${threads} ${ok ? "ok" : "FAILED"} ${message()} (${Date.now() - started} ms)`);
    failed ||= !ok;
  } catch (error) {
    console.log(`threads=${threads} FAILED ${error.message} ${message()}`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);
