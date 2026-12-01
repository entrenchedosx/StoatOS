/* Genuine SpiderMonkey acceptance script, run by /bin/js.elf in StoatOS.
 * Every check prints a line the host harness reads; quit(1) fails the suite. */
function check(name, condition) {
  if (!condition) {
    print("JS-FAIL " + name);
    quit(1);
  }
  print("JS-PASS " + name);
}

check("arithmetic", 1 + 2 * 3 === 7 && (1 << 10) === 1024);
check("strings", ("stoat" + "os").toUpperCase() === "STOATOS" && "abc".slice(1) === "bc");
check("objects", ({ name: "StoatOS", nested: { value: 42 } }).nested.value === 42);
check("arrays", [1, 2, 3].map(x => x * 2).join(",") === "2,4,6" && [4, 5, 6].reduce((a, b) => a + b, 0) === 15);
check("functions-closures", (() => {
  function makeAdder(n) { return x => x + n; }
  return makeAdder(5)(7) === 12;
})());

let caught = "";
try {
  throw new Error("stoatos");
} catch (error) {
  caught = error.message;
}
check("exceptions", caught === "stoatos");

if (typeof gc === "function") {
  gc();
  check("garbage-collection", true);
} else {
  print("JS-SKIP garbage-collection (no gc function)");
}

const bytes = new Uint8Array([1, 2, 3, 250]);
check("typed-arrays", bytes.length === 4 && bytes[3] === 250 && bytes.reduce((a, b) => a + b, 0) === 256);

let promised = 0;
Promise.resolve(41).then(value => { promised = value + 1; });
if (typeof drainJobQueue === "function") {
  drainJobQueue();
}
check("promises-microtasks", promised === 42);

function hotSum(limit) {
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    sum = (sum + ((i * 17) ^ (i >>> 3))) | 0;
  }
  return sum;
}
check("jit-hot-loop", hotSum(200000) === hotSum(200000) && typeof hotSum(10) === "number");

if (typeof WebAssembly === "object") {
  /* (module (func (export "answer") (result i32) i32.const 42)) */
  const wasmBytes = new Uint8Array([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7f,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x0a, 0x01, 0x06, 0x61, 0x6e, 0x73, 0x77, 0x65, 0x72, 0x00, 0x00,
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x41, 0x2a, 0x0b
  ]);
  const instance = new WebAssembly.Instance(new WebAssembly.Module(wasmBytes));
  check("webassembly", instance.exports.answer() === 42);

  const memory = new WebAssembly.Memory({ initial: 1 });
  const view = new Uint8Array(memory.buffer);
  view[0] = 7;
  view[65535] = 9;
  check("webassembly-memory", memory.buffer.byteLength === 65536 && view[0] === 7 && view[65535] === 9);

  /* (module (func (export "trap") unreachable)) */
  const trapBytes = new Uint8Array([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x08, 0x01, 0x04, 0x74, 0x72, 0x61, 0x70, 0x00, 0x00,
    0x0a, 0x05, 0x01, 0x03, 0x00, 0x00, 0x0b
  ]);
  let trapped = false;
  try {
    new WebAssembly.Instance(new WebAssembly.Module(trapBytes)).exports.trap();
  } catch (error) {
    trapped = error instanceof WebAssembly.RuntimeError;
  }
  check("webassembly-trap", trapped);
} else {
  print("JS-SKIP webassembly (disabled in this build)");
}

print("JS-DONE");
