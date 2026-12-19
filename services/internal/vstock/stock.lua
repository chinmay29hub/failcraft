local operation, value, replacement = ARGV[1], ARGV[2], ARGV[3]
local key = KEYS[1]

if operation == "release" then
    redis.call("INCRBY", key, value)
    return 1
end

if operation == "release_once" then
    if redis.call("EXISTS", KEYS[2]) == 1 then
        return 0
    end
    redis.call("INCRBY", key, value)
    redis.call("SET", KEYS[2], "1")
    return 1
end

local current = redis.call("GET", key) or "0"
if operation == "reserve" then
    -- Compare canonical decimal strings to keep full int64 precision in Lua.
    if current:sub(1, 1) == "-" or #current < #value or (#current == #value and current < value) then
        return 0
    end
    redis.call("DECRBY", key, value)
    return 1
end

if operation == "cas" then
    if current ~= value then
        return 0
    end
    redis.call("SET", key, replacement)
    return 1
end

return redis.error_reply("unknown stock operation")
