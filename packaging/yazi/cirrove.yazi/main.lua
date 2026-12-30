-- Only entry runs commands. The status bar and linemode share one window snapshot.
local M = {}

local function emit_refresh()
	local emit = ya.emit or ya.mgr_emit or ya.manager_emit
	emit("plugin", { "cirrove", "refresh" })
end

local function cwd()
	return tostring(cx.active.current.cwd)
end

-- An empty window can fill (or be re-sorted) without moving the viewport.
-- Compare exactly the URLs sent to the helper. NUL cannot occur in a path.
local function window_key(paths)
	local window = cx.active.current.window
	if not window then
		return nil
	end
	paths = paths or {}
	local first = #paths + 1
	for i = 1, math.min(1000, #window) do
		paths[#paths + 1] = tostring(window[i].url)
	end
	return table.concat(paths, "\0", first)
end

local function label(state, file)
	if not file or not state.mount or state.dir ~= cwd() then
		return ""
	end
	local path = tostring(file.url)
	if path:sub(1, #state.mount + 1) ~= state.mount .. "/"
		or path:sub(1, #state.dir + 1) ~= state.dir .. "/" then
		return ""
	end
	return state.entries[path:sub(#state.dir + 2)] or ""
end

function M:setup(opts)
	opts = opts or {}
	local config = os.getenv("YAZI_CONFIG_HOME")
	if not config or config == "" then
		local xdg = os.getenv("XDG_CONFIG_HOME")
		config = (xdg and xdg ~= "" and xdg or os.getenv("HOME") .. "/.config") .. "/yazi"
	end
	self.helper = config .. "/plugins/cirrove.yazi/helper.py"
	self.socket = opts.socket
	self.serial = 0

	local state = self
	function Linemode:cirrove()
		return label(state, self._file)
	end
	if opts.status_bar ~= false then
		Status:children_add(function()
			local text = label(state, cx.active.current.hovered)
			return text == "" and ui.Line {} or ui.Line { "[Cirrove: " .. text .. "]" }
		end, opts.order or 500, opts.side or Status.RIGHT)
	end

	local function schedule()
		if state.pending then
			return
		end
		if state.dir == cwd() and ya.time() < state.expires
			and (not state.mount or (state.offset == cx.active.current.offset
				and state.window_key == window_key())) then
			return
		end
		state.pending = true
		emit_refresh()
	end
	ps.sub("cd", schedule)
	ps.sub("hover", schedule)
	ps.sub("ind-sort", function(opt)
		schedule()
		return opt -- Preserve the user's sort settings on Yazi 26.
	end)
end

local snapshot = ya.sync(function(state, refresh)
	local current = cx.active.current
	local paths = {}
	local job = { helper = state.helper, socket = state.socket, paths = paths }
	if refresh then
		state.serial = (state.serial or 0) + 1
		state.pending = true
		job.dir, job.serial, job.offset = cwd(), state.serial, current.offset
		paths[1] = job.dir
		-- Reuse names Yazi already knows, including hidden files only when displayed.
		job.window_key = window_key(paths)
	else
		for _, file in pairs(cx.active.selected) do
			-- 25.x supplies URLs, 26.x supplies files.
			paths[#paths + 1] = tostring(file.url or file)
			if #paths > 200 then
				break
			end
		end
		if #paths == 0 and current.hovered then
			paths[1] = tostring(current.hovered.url)
		end
	end
	return job
end)

local publish = ya.sync(function(state, dir, serial, offset, key, result)
	if serial ~= state.serial then
		return
	end
	state.pending = false
	if dir ~= cwd() or offset ~= cx.active.current.offset or key ~= window_key() then
		state.pending = true
		emit_refresh()
		return
	end
	state.dir, state.offset, state.expires = dir, offset, ya.time() + 2
	state.window_key = key
	state.mount, state.entries = result.mount, result.entries or {}
	local render = ui.render or ya.render
	render()
end)

local invalidate = ya.sync(function(state)
	-- A refresh started before an offline action must never publish over it.
	state.serial = (state.serial or 0) + 1
	state.expires = 0
	state.pending = true
	emit_refresh()
end)

local function invoke(python, job, action, print_only)
	local command = Command(python):arg("-B"):arg(job.helper):arg(action)
	if job.socket then
		command:arg("--socket"):arg(job.socket)
	end
	if job.window_key then
		command:arg("--window")
	end
	if print_only then
		command:arg("--print-only")
	end
	for _, path in ipairs(job.paths) do
		command:arg(path)
	end
	return command:output()
end

local function query(job, action, print_only)
	if not job.helper then
		return { error = "Enable Cirrove in init.lua first." }
	end
	local output, err = invoke("/usr/bin/python3", job, action, print_only)
	-- Only ENOENT proves the interpreter never started. Never replay a pin on I/O failure.
	if not output and (err == 2 or (err and type(err) ~= "number" and err.code == 2)) then
		output = invoke("python3", job, action, print_only)
	end
	if output and output.status.success then
		local result = ya.json_decode(output.stdout)
		if type(result) == "table" then
			return result
		end
	end
	return { error = "Could not run the Cirrove helper." }
end

function M:entry(job)
	local action = job.args[1] or "refresh"
	if action == "refresh" then
		ya.sleep(0.08)
		local view = snapshot(true)
		local result = query(view, "poll-dir")
		publish(view.dir, view.serial, view.offset, view.window_key, result)
		return
	end

	local target = snapshot(false)
	local pins = action == "pin" or action == "unpin"
	local result
	if #target.paths == 0 or (not pins and #target.paths ~= 1) then
		result = { error = "Choose one item." }
	elseif #target.paths > 200 then
		result = { error = "Select at most 200 items." }
	else
		result = query(target, action, job.args.print_only or job.args["print-only"])
		if pins then
			invalidate()
		end
	end
	ya.notify {
		title = "Cirrove",
		content = result.error or result.notice or "Cirrove is unavailable.",
		level = result.notice and "info" or "warn",
		timeout = result.notice and result.notice:find("https://", 1, true) and 12 or 4,
	}
end

return M
