import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { saveRanges } from "../website/range-download.mjs";

const chunk = 2 * 1024 * 1024;
const data = Buffer.alloc(chunk * 9 + 321);
for (let n = 0; n < data.length; n += chunk) data[n] = n / chunk;
const entry = { url: "https://fixture.invalid/test.exe", size: data.length, sha256: createHash("sha256").update(data).digest("hex") };
function response(start, end, tag = '"v1"') {
  return new Response(data.subarray(start, end + 1), { status: 206, headers: {
    "Content-Range": `bytes ${start}-${end}/${data.length}`, ETag: tag,
  } });
}

test("a slow first chunk does not stall the window and retry preserves order", async t => {
  let pending = 0, peak = 0, release, retries = 0, count = 0, progress = 0;
  let unblock;
  const first = new Promise(r => { unblock = r; });
  const timeout = setTimeout(() => unblock(), 2500);
  t.after(() => clearTimeout(timeout));
  t.mock.method(globalThis, "fetch", async (_, { headers }) => {
    const [start,end] = headers.Range.slice(6).split("-").map(Number);
    if (end === 0) return response(0,0);
    assert.equal(headers["If-Range"], '"v1"');
    peak = Math.max(peak, ++pending);
    try {
      await new Promise(resolve => setImmediate(resolve));
      if (start === 0) await first;
      if (start === chunk * 5) { release = count; unblock(); }
      if (start === chunk * 3 && retries++ === 0) return new Response(null, {status: 503});
      return response(start,end);
    } finally { pending--; }
  });
  const writer = { async write(bytes) { assert.deepEqual(Buffer.from(bytes), data.subarray(count, count+bytes.length)); count+=bytes.length; }, async close() {}, async abort() { assert.fail(); } };
  await saveRanges(entry, { createWritable: async () => writer }, new AbortController().signal, n => { assert.ok(n>=progress && n<=data.length); progress=n; });
  assert.equal(release, 0); assert.equal(retries,2); assert.equal(peak,4);
  assert.equal(count,data.length); assert.equal(progress,data.length);
});

test("mismatched ETag never commits", async t => {
  let aborted = false;
  t.mock.method(globalThis, "fetch", async (_, {headers}) => {
    const [a,b] = headers.Range.slice(6).split("-").map(Number);
    return response(a,b,b===0 ? '"v1"' : '"v2"');
  });
  const writer = { async write() {}, async close() {assert.fail();}, async abort() {aborted=true;} };
  await assert.rejects(saveRanges(entry, {createWritable: async () => writer}, new AbortController().signal, ()=>{}), /version changed/);
  assert.equal(aborted,true);
});

test("a truncated range resumes at the first missing byte", async t => {
  let cut = false, resumed = false, last = 0;
  t.mock.method(globalThis, "fetch", async (_, {headers}) => {
    const [a,b] = headers.Range.slice(6).split("-").map(Number);
    if (!cut && a === 0 && b > 0) {
      cut = true;
      return new Response(data.subarray(0,1234), { status: 206, headers: { ETag: '"v1"', "Content-Range": `bytes 0-${b}/${data.length}` }});
    }
    if (a === 1234) { resumed = true; assert.equal(headers["If-Range"], '"v1"'); }
    return response(a,b);
  });
  const writer = { async write() {}, async close() {}, async abort() {assert.fail();} };
  await saveRanges(entry,{createWritable:async()=>writer},new AbortController().signal,n=>{last=n;});
  assert.ok(resumed); assert.equal(last,data.length);
});
