#!/usr/bin/env node
"use strict";
// Read a single explicitly selected local report. Never forward free-form
// metadata, diagnostic strings, path names, commands or native identities.
const fs = require("node:fs");
const assert = require("node:assert/strict");

function count(value) {
  assert(Number.isSafeInteger(value) && value >= 0);
  return value;
}
function number(value) {
  assert(Number.isFinite(value) && value >= 0);
  return value;
}
function summary(values) {
  if (values.every(v => v == null)) return null;
  values.forEach(number);
  return {first:values[0], min:Math.min(...values), peak:Math.max(...values),
    last:values.at(-1), delta:values.at(-1)-values[0]};
}
function resources(rows, seconds) {
  const fields={};
  for(const key of ["rss","private_bytes","handles","threads","files","temporary","cpu_ms",
      "queue","pending","jobs","active","outstanding","ledger","operations","sockets","ipc_files"]) {
    const stats=summary(rows.map(row=>row[key]));
    if(stats) fields[key]=stats;
  }
  if(fields.cpu_ms && seconds>0 && fields.cpu_ms.delta>=0)
    fields.cpu_percent_of_one_core=+(fields.cpu_ms.delta/(seconds*10)).toFixed(3);
  return fields;
}
function summarize(report) {
  const ui=report.scenario==="stability";
  const wsh=!ui && Object.hasOwn(report,"probes");
  const files=!ui && !wsh && Object.hasOwn(report,"failures");
  const rows=ui?report.resources:report.samples;
  assert(Array.isArray(rows) && rows.length>0 && rows.length<10000);
  const sampled=number(rows.at(-1).seconds)-number(rows[0].seconds);
  assert(rows.every((r,i)=>i===0 || number(r.seconds)>=rows[i-1].seconds));
  const format=ui?"securecrt_loopback":wsh?"wsh_sdk_double":files?"file_ipc_double":"tcp_double";
  const totals=resources(rows,sampled);
  const clients=rows.map(s=>wsh?s.procs:s.processes);
  if(files || wsh)assert(clients.every(p=>Array.isArray(p) && p.length===2));
  const components=ui?{
    host:resources(rows.map(s=>s.host),sampled),
    core:resources(rows.map(s=>s.core),sampled),
  }:files||wsh?{
    first_client:resources(clients.map(p=>p[0]),sampled),
    second_client:resources(clients.map(p=>p[1]),sampled),
  }:{};
  const reportDone=report.state===(ui?"passed":"completed");
  const requested=count(report.requested_seconds??0);
  const elapsed=number(report.elapsed_seconds);
  const observed=count(ui||files||wsh?report.sends:report.observed_sends);
  const gaps=count(ui?(report.degraded_observations||[]).length:
    wsh?0:files?(report.injected_heartbeat_gaps??0):report.injected_read_disconnects);
  const recovered=count(report.recovered??0);
  const diagnostics={
    failed_checks:ui?Number(report.state==="failed"):count(files||wsh?report.failures:report.failure_count),
    misroutes:count(report.misroutes),duplicates:count(report.duplicates),
    unexpected:ui?count(report.unexpected):0,
  };
  const idle=(t,...keys)=>keys.every(k=>t[k]?.peak===0);
  const idleClient=t=>idle(t,"pending","active","outstanding");
  const quiet=ui?idleClient(totals):wsh?idle(totals,"pending"):
    files?idle(totals,"ipc_files") && Object.values(components).every(idleClient):
    idle(totals,"queue","active","outstanding");
  const processes=ui||files||wsh?Object.values(components):[totals];
  const noTemporary=processes.every(t=>t.temporary?.peak===0);
  const temporaryCleared=processes.every(t=>t.temporary?.last===0);
  // Check both ends of the run as well as the intervals between snapshots.
  // The slowest controller samples after four 90-second rounds. A sparse
  // pair of samples must not qualify as a day of continuous measurements.
  const maxGap=Math.max(rows[0].seconds,elapsed-rows.at(-1).seconds,
    ...rows.slice(1).map((s,i)=>s.seconds-rows[i].seconds));
  const coverage=maxGap<=720;
  const last=rows.at(-1);
  const consistent=ui ? report.uncertain===false && report.processes===1 && report.stopped===report.exited &&
      report.exited===report.processes && last.operations===observed :
    wsh?report.stopped===4 && report.probes===2 && observed===4*count(report.rounds) &&
      last.procs[0].ledger+last.procs[1].ledger===observed+report.probes :
    files?last.processes[0].ledger+last.processes[1].ledger===observed :
      observed===report.unique_sends && last.ledger===observed;
  const clean=reportDone && elapsed>=requested && last.seconds<=elapsed+0.01 &&
    rows.length>=2 && observed>0 && quiet && temporaryCleared && consistent && coverage &&
    Object.values(diagnostics).every(n=>n===0) && gaps===recovered;
  const outcome=clean ? (!noTemporary?"completed_with_transient_files":gaps?"completed_with_recovery":"completed") :
    report.state==="running"?"in_progress":"failed_or_incomplete";
  const latency={};
  for(const key of ["list","reuse","exec","receipt","duplicate","status","bind","securecrt_exec",
      "securecrt_reuse","xshell_exec","xshell_reuse","list_during_gap","heartbeat_after_gap"]) {
    const stats=ui?report[({list:"list_ms",reuse:"heartbeat_ms",exec:"command_ms"})[key]]:report.latency_ms?.[key];
    if (stats?.count) {
      assert(stats.p50<=stats.p95 && stats.p95<=stats.p99 && stats.p99<=stats.max);
      latency[key]={count:count(stats.count),p50:number(stats.p50),p95:number(stats.p95),
        p99:number(stats.p99),max:number(stats.max)};
    }
  }
  assert(typeof report.binary_sha256==="string" && /^[a-f0-9]{64}$/.test(report.binary_sha256));
  return {format,binary_sha256:report.binary_sha256,outcome,requested_seconds:requested,elapsed_seconds:elapsed,
    completed_24h:clean && !wsh && requested>=86400 && elapsed>=86400,
    max_sample_gap_seconds:+maxGap.toFixed(3),sampling_coverage:coverage,
    samples:rows.length,requests:ui?null:count(report.requests),sends:observed,
    ...(wsh?{probes:count(report.probes),stopped:count(report.stopped),profiled:Array.isArray(report.profile),
      serial:report.serial===true}:{}),
    ...diagnostics,observed_gaps:gaps,recovered,queues_clear_at_samples:quiet,
    queues_and_temp_clear_at_samples:quiet && noTemporary,temporary_clear_at_end:temporaryCleared,
    latency_ms:latency,totals,...components};
}
if(require.main===module) {
  try {
    assert.equal(process.argv.length,3);
    const report=JSON.parse(fs.readFileSync(process.argv[2],"utf8").replace(/^\uFEFF/,""));
    const value=summarize(report);
    console.log(JSON.stringify(value,null,2));
    if(!value.outcome.startsWith("completed"))process.exitCode=2;
  } catch {
    console.error("Cannot summarize this report. Check its format and wait for a complete snapshot.");
    process.exitCode=1;
  }
}
module.exports={summarize};
