// The fixtures of the tests, made with graphql-js, the reference implementation:
//   node tests/tool/fixtures.cjs <the module graphql> tests/fixtures
// roots.json: the introspection of roots.sdl; <name>.graphql: the SDL graphql-js
// prints of each <name>.json, which the tests compare to that of gqlls.
const g = require(process.argv[2]);
const fs = require("fs");
const dir = process.argv[3];
const sdl = fs.readFileSync(dir + "/roots.sdl", "utf8");
const intro = g.introspectionFromSchema(g.buildSchema(sdl), { oneOf: true, specifiedByUrl: true, directiveIsRepeatable: true, inputValueDeprecation: true });
fs.writeFileSync(dir + "/roots.json", JSON.stringify({ data: intro }, null, 1));
for (const f of fs.readdirSync(dir).filter((f) => f.endsWith(".json"))) {
  const j = JSON.parse(fs.readFileSync(dir + "/" + f, "utf8"));
  fs.writeFileSync(dir + "/" + f.replace(/\.json$/, ".graphql"), g.printSchema(g.buildClientSchema(j.data || j)));
}
