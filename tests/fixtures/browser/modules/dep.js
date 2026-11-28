globalThis.__depLoads = (globalThis.__depLoads || 0) + 1;
console.log("dep-evaluated=" + globalThis.__depLoads);

export default "default-dep";
export const named = "named-dep";
export const renamedValue = "renamed-dep";
