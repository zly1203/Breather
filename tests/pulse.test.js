"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { releases, validRepo, collect } = require("../tools/pulse/pulse.js");

const dmg = (version, count, suffix = "_signed_gh234.1") => ({
  name: "Breather_" + version + "_universal" + suffix + ".dmg",
  download_count: count, state: "uploaded", size: 123
});
const release = (v,...assets) => ({
  tag_name:"v" + v, published_at:"2026-12-10T00:00:00Z", assets,
  draft:false, prerelease:false
});

test("Pulse separates legacy downloads, omitting betas, unsigned artifacts and checksums", () => {
  const data = [
    release("0.1.0", dmg("0.1.0",2,"")),
    release("0.2.0", dmg("0.2.0",7), dmg("0.2.1",22), dmg("0.2.0",42,"_internal-unsigned_gh34.1"),
      {...dmg("0.2.0",55), name:"SHA256SUMS.txt"}),
    {...release("0.3.0",dmg("0.3.0",9)),draft:true},
    {...release("0.4.0",dmg("0.4.0",20)),prerelease:true},
    release("0.5.0",{...dmg("0.5.0",80),state:"starter"})
  ];
  assert.deepEqual(releases(data,true).map(x=>[x.tag,x.legacy,x.count]),
    [["v0.1.0",true,2],["v0.2.0",false,7]]);
  assert.throws(() => releases([release("0.2.0",dmg("0.2.0"))],true));
});

test("Pulse handles another project's installers and rejects malformed repository inputs", () => {
  for (const name of ["https://github.com/a/b","a/..","a/b?secret","a/b/c","x/.", "a/#b"])
    assert.equal(validRepo(name), false);
  assert.equal(validRepo("demo/Other_app-2"), true);
  const rows = releases([release("1.2.0",{...dmg("1",3), name:"App-arm.pkg"},
    {...dmg("1",10),name:"src.zip"})],false);
  assert.equal(rows[0].count,3);
});

test("Pulse keeps a failed release request distinct from zero, excludes PRs, paginates and omits credentials", async t => {
  t.mock.method(globalThis, "fetch", async (url, opts) => {
    assert.match(url,/^https:\/\/api\.github\.com\/repos\/demo\/other\//);
    assert.equal(opts.credentials,"omit");
    assert.equal(opts.redirect,"error");
    if (url.includes("/releases?")) return {ok:false,status:403};
    const data = url.includes("/issues?") ?
      (url.endsWith("&page=1") ? Array(100).fill({state:"open",pull_request:{}}) :
        [{state:"open"},{state:"closed"}]) : {workflow_runs:[]};
    return {ok:true,json:async()=>data};
  });
  const [downloads,feedback,ci] = await collect("demo/other");
  assert.equal(downloads.status,"rejected");
  assert.equal(feedback.value,1);
  assert.equal(ci.status,"fulfilled");
  assert.equal(ci.value,undefined);
});
