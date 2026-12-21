#!/usr/bin/env node
"use strict";
const assert = require("node:assert/strict");
const { summarize } = require("./stability_summary");

const stats={count:8,p50:1,p95:2,p99:3,max:5};
const idle={pending:0,active:0,outstanding:0,jobs:1,ledger:1,temporary:0};
const base={
  state:"completed",binary_sha256:"b".repeat(64),requested_seconds:86400,elapsed_seconds:86400.1,
  observed_sends:2,unique_sends:2,requests:120,misroutes:0,duplicates:0,failure_count:0,
  injected_read_disconnects:1,recovered:1,marker:"private-label",
  latency_ms:{list:stats,"private-label":stats},
  samples:Array.from({length:241},(_,i)=>i*360).map(seconds=>({...idle,seconds,queue:0,ledger:2,handles:8,
    cpu_ms:seconds*10,private:"private-label"}))
};
const good=summarize(base);
assert.equal(good.completed_24h,true);
assert.equal(good.outcome,"completed_with_recovery");
assert.equal(good.totals.cpu_percent_of_one_core,1);
assert(!JSON.stringify(good).includes("private-label"));
for(const change of [
  {state:"running"},{state:"failed"},{recovered:0},{misroutes:1},{duplicates:1},
  {elapsed_seconds:86399.99},{unique_sends:1},{failure_count:1},
  {samples:[base.samples[0],base.samples.at(-1)]},
  {samples:base.samples.slice(0,-4)},
  {samples:base.samples.map(s=>({...s,queue:undefined}))},
  {samples:[...base.samples.slice(0,-1),{...base.samples.at(-1),temporary:1}]},
]) {
  const result=summarize({...base,...change});
  assert.equal(result.completed_24h,false);
  assert(!result.outcome.startsWith("completed"));
}
const file={...base,failures:0,sends:2,injected_heartbeat_gaps:1,
  samples:base.samples.map(s=>({seconds:s.seconds,ipc_files:0,processes:[idle,idle]}))};
assert.equal(summarize(file).completed_24h,true);
const wsh={...base,failures:0,sends:4,probes:2,stopped:4,rounds:1,recovered:0,
  requested_seconds:0,elapsed_seconds:1,
  samples:[0,1].map(s=>({seconds:s,pending:0,procs:[0,1].map(()=>({temporary:1-s,ledger:3}))}))};
assert.equal(summarize(wsh).outcome,"completed_with_transient_files");
assert.equal(summarize(wsh).queues_and_temp_clear_at_samples,false);
assert.equal(summarize(wsh).temporary_clear_at_end,true);
assert.equal(summarize({...wsh,stopped:3}).outcome,"failed_or_incomplete");
assert.equal(summarize({...wsh,sends:5}).outcome,"failed_or_incomplete");
const ui={...base,scenario:"stability",state:"passed",sends:2,unexpected:0,processes:1,stopped:1,exited:1,
  recovered:0,uncertain:false,command_ms:stats,resources:base.samples.map(s=>({...s,operations:2,host:idle,core:idle}))};
assert.equal(summarize(ui).completed_24h,true);
assert.equal(summarize({...ui,uncertain:true}).completed_24h,false);
assert.equal(summarize({...ui,exited:0}).completed_24h,false);
assert.throws(()=>summarize({...base,binary_sha256:"private-label"}));
assert.throws(()=>summarize({...base,binary_sha256:["b".repeat(64)]}));
console.log("PASS: summary separates simulated report states, elapsed duration, lost evidence, recovery, redaction and cleanup");
