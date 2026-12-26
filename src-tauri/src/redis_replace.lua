local key, staged = KEYS[1], KEYS[2]
local kind, original, replacement = ARGV[1], cjson.decode(ARGV[2]), cjson.decode(ARGV[3])
local lifetime = redis.call('PTTL', key)
local function conflict()
  return redis.error_reply('Key 已变化或过期，请刷新后再编辑')
end
if redis.call('TYPE', key).ok ~= kind or lifetime == -2 then return conflict() end
if redis.call('EXISTS', staged) ~= 0 then return redis.error_reply('临时键冲突，请重试') end
if kind == 'string' then
  if redis.call('GET', key) ~= original then return conflict() end
  redis.call('SET', staged, replacement, 'PX', 60000)
else
  local counts = {hash='HLEN', list='LLEN', set='SCARD', zset='ZCARD'}
  if redis.call(counts[kind], key) ~= #original then return conflict() end
  for index, item in ipairs(original) do
    if kind == 'hash' and redis.call('HGET', key, item.field) ~= item.value then return conflict() end
    if kind == 'list' and redis.call('LINDEX', key, index - 1) ~= item then return conflict() end
    if kind == 'set' and redis.call('SISMEMBER', key, item) ~= 1 then return conflict() end
    if kind == 'zset' and tonumber(redis.call('ZSCORE', key, item.member)) ~= item.score then return conflict() end
  end
  if #replacement == 0 then return redis.error_reply('空集合会删除整个 Key，请使用删除操作') end
  for index, item in ipairs(replacement) do
    if kind == 'hash' then redis.call('HSET', staged, item.field, item.value)
    elseif kind == 'list' then redis.call('RPUSH', staged, item)
    elseif kind == 'set' then redis.call('SADD', staged, item)
    else redis.call('ZADD', staged, item.score, item.member) end
    if index == 1 then redis.call('PEXPIRE', staged, 60000) end
  end
  if redis.call(counts[kind], staged) ~= #replacement then
    redis.call('DEL', staged)
    return redis.error_reply('集合中存在重复成员或字段')
  end
end
if ARGV[4] ~= '' then lifetime = tonumber(ARGV[4]) * 1000 end
if lifetime >= 0 then redis.call('PEXPIRE', staged, math.max(1, lifetime))
else redis.call('PERSIST', staged) end
local renamed = redis.pcall('RENAME', staged, key)
if renamed.err then
  redis.pcall('DEL', staged)
  return renamed
end
return 1
