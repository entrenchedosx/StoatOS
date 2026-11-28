import def, { named, renamedValue as renamed } from "./dep.js";
import * as ns from "./dep.js";
import { reNamed, reOwn, starOne } from "./reexport.js";
import { liveValue, bump } from "./live.js";
import { child } from "./sub/child.js";
import { up } from "./up.js";
import { absolute } from "/modules/absolute.js";
import { full } from "http://10.0.2.2:__PORT__/modules/full.js";
import { httpsValue } from "https://10.0.2.2:8443/modules/https.js";
import { cycleA } from "./cycle-a.js";
import { cycleB } from "./cycle-b.js";

var tbModuleSecret = "module-only";

console.log("module-this-undefined=" + (this === undefined));
console.log("default=" + def);
console.log("named=" + named);
console.log("renamed=" + renamed);
console.log("namespace=" + (ns.named === "named-dep" && ns.default === "default-dep"));
console.log("re-named=" + reNamed);
console.log("re-own=" + reOwn);
console.log("star-one=" + starOne);
console.log("live-before=" + liveValue);
bump();
console.log("live-after=" + liveValue);
console.log("child=" + child);
console.log("up=" + up);
console.log("absolute=" + absolute);
console.log("full=" + full);
console.log("https=" + httpsValue);
console.log("cycle-values=" + cycleA + "," + cycleB);

var box = document.getElementById("done");
console.log("module-dom=" + (box ? "ok" : "missing"));
if (box) {
  box.style.background = "#2e7d32";
  box.textContent = "modules ok";
}
console.log("modules-done=1");
