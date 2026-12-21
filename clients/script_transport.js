"use strict";
// Optional wrapper. A raw execute(command) callback cannot enforce the MCP
// policy against the complete source, bind the destination or verify links.
const { createHash } = require("node:crypto");
const identifier = /^[A-Za-z0-9_.-]{1,128}$/;

async function uploadScript(client, source, destination, options = {}) {
  if (typeof client?.tool !== "function")
    throw new Error("Use a bound MCP client.tool(name, params). Raw command callbacks are disabled.");
  const {session_id, expected_destination, operation_id, overwrite, confirmed_transfer, timeout_ms} = options;
  if (confirmed_transfer !== true || typeof overwrite !== "boolean" ||
      typeof operation_id !== "string" || !identifier.test(operation_id) ||
      typeof session_id !== "string" || !session_id.startsWith("openssh/") ||
      typeof expected_destination !== "string" || !expected_destination ||
      Object.keys(options).some(key => !["session_id","expected_destination","operation_id",
        "overwrite","confirmed_transfer","timeout_ms"].includes(key)))
    throw new Error("Explicit OpenSSH exec session, destination, operation ID and transfer/overwrite decisions required.");
  if (typeof destination !== "string" || !destination.startsWith("/") ||
      !/\/\.securecrt-mcp-transfer\/[^./][^/]*\.(?:sh|py)$/i.test(destination) ||
      /[\x00-\x1f\\:]/.test(destination) || destination.split("/").some(p => p === "." || p === ".."))
    throw new Error("Use an explicit script filename in the private transfer directory.");
  if (typeof source !== "string" || source !== Buffer.from(source, "utf8").toString("utf8") || /\r(?!\n)/.test(source))
    throw new Error("UTF-8 source with LF or CRLF required.");
  const content = source.replace(/^\uFEFF/, "").replaceAll("\r\n", "\n");
  const bytes = Buffer.byteLength(content, "utf8");
  if (!bytes || bytes > 1048576) throw new Error("Use 1..1048576 UTF-8 bytes.");
  const digest = createHash("sha256").update(content).digest("hex");
  let receipt;
  try {
    receipt = await client.tool("connector_upload", {session_id, expected_destination,
      operation_id, overwrite, confirmed_transfer, timeout_ms, remote_path:destination, content});
  } catch {
    // Request may have reached the worker. Do not expose client error payloads,
    // send a second write or issue speculative cleanup.
  }
  const proof = receipt?.transfer;
  if (receipt?.state !== "completed" || receipt.sent !== true || receipt.requires_idle_ack ||
      receipt.operation_id !== operation_id || receipt.session_id !== session_id ||
      !receipt.command_id || receipt.exit_code !== 0 || proof?.state !== "verified" ||
      proof.direction !== "upload" || proof.published !== true || proof.executed !== false ||
      proof.bytes !== bytes || proof.sha256 !== digest || proof.mode !== "0600") {
    const error = new Error("Upload unverified. Inspect the original operation and private destination. Never retry automatically.");
    error.operation_id = operation_id;
    error.last_command_id = receipt?.command_id ?? null;
    error.error_code = proof?.error_code ?? receipt?.error_code ?? "transfer_unknown";
    error.staging_name = proof?.staging_name ?? null;
    error.automatic_retry = false;
    throw error;
  }
  return {uploaded:true,executed:false,path:destination,sha256:digest,bytes,rpc_calls:1,
    mode:proof.mode,operation_id,command_id:receipt.command_id};
}

module.exports = {uploadScript};
