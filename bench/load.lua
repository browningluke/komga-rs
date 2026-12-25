-- Sends the requests of a file in turn, and prints the results as JSON. Every client starts at another request.
local requests, at = {}, 0
local threads = 0

function setup(thread)
  thread:set("offset", threads)
  threads = threads + 1
end

function init(args)
  for line in io.lines(args[1]) do
    local method, path, body = line:match("^(%S+)\t(%S+)\t?(.*)$")
    local headers = { ["Cookie"] = "KOMGA-SESSION=" .. args[2] }
    if body ~= "" then headers["Content-Type"] = "application/json" end
    requests[#requests + 1] = wrk.format(method, path, headers, body ~= "" and body or nil)
  end
  at = offset * 7
end

function request()
  at = at + 1
  return requests[at % #requests + 1]
end

function done(summary, latency)
  local errors = summary.errors
  io.write(string.format('JSON{"requests": %d, "seconds": %f, "bytes": %d, "median_ms": %f, "p95_ms": %f, "failed": %d, "refused": %d}\n', summary.requests, summary.duration / 1e6,
    summary.bytes, latency:percentile(50) / 1000, latency:percentile(95) / 1000, errors.connect + errors.read + errors.write + errors.timeout, errors.status))
end
