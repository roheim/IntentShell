// mdb.js: the database half of the IntentShell `mongodb` module (command: mdb).
//
// It is run by module.ish as:   mongosh --quiet --nodb --norc mdb.js
// and is steered only through environment variables, so no credential ever
// appears on a command line:
//
//   MDB_CMD    what to do (health, perf, ops, slow, ...)
//   MDB_ARGS   space separated options for that command (validated by module.ish)
//   MDB_JSON   1 to print one JSON document instead of text
//   MDB_LOCAL  extra "level|message" lines from the shell (process, config, log checks)
//   MDB_URI    full connection string (may contain a password; never printed)
//   MDB_HOST, MDB_PORT, MDB_TLS, MDB_TLS_CA, MDB_TIMEOUT_MS
//   MDB_USER, MDB_PASSWORD, MDB_AUTHDB
//
// Everything here only reads, except the two explicit actions `killop` and
// `profile`. Passwords, hashes and query documents are never printed.
//
// The file runs under mongosh, and under plain node in the tests, where `Mongo`,
// `print` and `sleep` are replaced by fakes.

function mdbMain(env, api) {
  'use strict';

  var args = (env.MDB_ARGS || '').split(/\s+/).filter(function (s) { return s.length > 0; });
  var asJson = env.MDB_JSON === '1';

  // ------------------------------------------------------------ helpers --

  function num(x) {
    if (x === undefined || x === null) return 0;
    if (typeof x === 'number') return x;
    if (typeof x.toNumber === 'function') return x.toNumber();
    var v = Number(x.toString());
    return isNaN(v) ? 0 : v;
  }
  function get(o, path, dflt) {
    var cur = o, parts = path.split('.');
    for (var i = 0; i < parts.length; i++) {
      if (cur === undefined || cur === null) return dflt;
      cur = cur[parts[i]];
    }
    return cur === undefined || cur === null ? dflt : cur;
  }
  function fmtBytes(b) {
    b = num(b);
    var u = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'], i = 0;
    while (Math.abs(b) >= 1024 && i < u.length - 1) { b /= 1024; i++; }
    return (i === 0 ? String(Math.round(b)) : b.toFixed(1)) + ' ' + u[i];
  }
  function fmtDur(s) {
    s = Math.floor(num(s));
    var d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
    if (d > 0) return d + 'd ' + h + 'h';
    if (h > 0) return h + 'h ' + m + 'm';
    if (m > 0) return m + 'm ' + (s % 60) + 's';
    return s + 's';
  }
  function fmtInt(n) { return Math.round(num(n)).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ','); }
  function round(n, d) { var p = Math.pow(10, d === undefined ? 1 : d); return Math.round(num(n) * p) / p; }
  function pct(a, b) { return b > 0 ? round(100 * a / b, 1) : 0; }
  function iso(d) { try { return new Date(d).toISOString().replace(/\.\d+Z$/, 'Z'); } catch (e) { return '-'; } }
  function redact(s) { return String(s).replace(/(:\/\/)[^\/@\s]*@/g, '$1***@'); }

  function table(header, rows, right) {
    right = right || [];
    var all = [header].concat(rows), w = [], i, r, lines = [];
    for (r = 0; r < all.length; r++)
      for (i = 0; i < header.length; i++) w[i] = Math.max(w[i] || 0, String(all[r][i] === undefined ? '' : all[r][i]).length);
    for (r = 0; r < all.length; r++) {
      var cells = [];
      for (i = 0; i < header.length; i++) {
        var v = String(all[r][i] === undefined ? '' : all[r][i]);
        var padn = w[i] - v.length, pad = new Array(padn + 1).join(' ');
        cells.push(right.indexOf(i) >= 0 ? pad + v : v + pad);
      }
      lines.push(cells.join('  ').replace(/\s+$/, ''));
    }
    return lines;
  }

  function opt(name, dflt) {
    var i = args.indexOf(name);
    return i >= 0 && i + 1 < args.length ? args[i + 1] : dflt;
  }
  function flag(name) { return args.indexOf(name) >= 0; }
  function positional() {
    var out = [];
    for (var i = 0; i < args.length; i++) {
      if (args[i].charAt(0) === '-') { if (['--min-secs', '--ms', '-n', '--level'].indexOf(args[i]) >= 0) i++; continue; }
      out.push(args[i]);
    }
    return out;
  }

  function out(line) { api.print(line); }
  function fail(msg, code) { out('mdb: ' + redact(msg)); api.exit(code || 3); throw new Error('exit'); }

  // ------------------------------------------------------------ connect --

  var conn, admin;
  function connect() {
    var uri = env.MDB_URI;
    if (!uri) {
      var host = env.MDB_HOST || '127.0.0.1', port = env.MDB_PORT || '27017';
      uri = 'mongodb://' + (host.indexOf(':') >= 0 && host.charAt(0) !== '[' ? '[' + host + ']' : host) + ':' + port + '/?directConnection=true&serverSelectionTimeoutMS=' + (env.MDB_TIMEOUT_MS || '4000') + '&appName=ish-mdb';
      if (env.MDB_TLS === '1') {
        uri += '&tls=true';
        if (env.MDB_TLS_CA) uri += '&tlsCAFile=' + encodeURIComponent(env.MDB_TLS_CA);
      }
    }
    conn = new api.Mongo(uri);
    admin = conn.getDB('admin');
    if (env.MDB_USER) {
      conn.getDB(env.MDB_AUTHDB || 'admin').auth(env.MDB_USER, env.MDB_PASSWORD || '');
    }
  }

  // run a command, returning {} with .error on failure so one denied section never kills a report
  function cmd(db, c) {
    try {
      var r = db.runCommand(c);
      return r;
    } catch (e) { return { ok: 0, error: String(e && e.message || e), code: e && e.code }; }
  }
  function acmd(c) { return cmd(admin, c); }
  function ok(r) { return r && num(r.ok) === 1; }
  function safe(f, dflt) { try { return f(); } catch (e) { return dflt === undefined ? { error: String(e && e.message || e) } : dflt; } }
  function denied(r) { return r && r.error && /not authorized|requires authentication|Unauthorized/i.test(r.error); }
  function dbNames() {
    var r = acmd({ listDatabases: 1, nameOnly: true });
    if (!ok(r)) return null;
    return r.databases.map(function (d) { return d.name; });
  }
  function aggregate(db, coll, pipeline) {
    var r = cmd(db, { aggregate: coll, pipeline: pipeline, cursor: {} });
    if (!ok(r)) return null;
    var docs = r.cursor.firstBatch.slice(), id = r.cursor.id, guard = 0;
    while (id && num(id) !== 0 && guard++ < 50) {
      var m = cmd(db, { getMore: id, collection: coll });
      if (!ok(m)) break;
      docs = docs.concat(m.cursor.nextBatch);
      id = m.cursor.id;
    }
    return docs;
  }
  function currentOps(idle) {
    var r = cmd(admin, { aggregate: 1, pipeline: [{ $currentOp: { allUsers: true, idleConnections: !!idle } }], cursor: {} });
    if (ok(r)) return r.cursor.firstBatch;
    var o = cmd(admin, { currentOp: 1, $all: !!idle });
    if (ok(o)) return o.inprog;
    return null;
  }

  // -------------------------------------------------------- collectors --

  var C = {}, T = {};   // C[name]() -> data object, T[name](data) -> text lines

  function server() {
    var ss = acmd({ serverStatus: 1 });
    if (!ok(ss)) return ss;
    return ss;
  }
  function hello() {
    var h = acmd({ hello: 1 });
    if (!ok(h)) h = acmd({ isMaster: 1 });
    return h;
  }
  function roleOf(h) {
    if (!ok(h)) return 'unknown';
    if (h.msg === 'isdbgrid') return 'mongos';
    if (!h.setName) return 'standalone';
    if (h.arbiterOnly) return 'arbiter';
    if (h.isWritablePrimary || h.ismaster) return 'primary';
    if (h.secondary) return 'secondary';
    return 'other';
  }

  // ---- facts: the short summary used by status, info and the shell

  C.facts = function () {
    var bi = acmd({ buildInfo: 1 }), ss = server(), h = hello();
    if (!ok(ss)) fail((ss && ss.error ? ss.error : 'cannot read server status') + (denied(ss) ? ' (set MDB_USER and MDB_PASSWORD, or MDB_URI)' : ''));
    var cache = get(ss, 'wiredTiger.cache', {});
    return {
      version: bi.version || get(ss, 'version', ''),
      process: get(ss, 'process', 'mongod'),
      host: get(ss, 'host', ''),
      uptime_s: num(get(ss, 'uptime', 0)),
      role: roleOf(h),
      replica_set: h.setName || '',
      storage_engine: get(ss, 'storageEngine.name', ''),
      connections_current: num(get(ss, 'connections.current', 0)),
      connections_available: num(get(ss, 'connections.available', 0)),
      resident_mb: num(get(ss, 'mem.resident', 0)),
      cache_used_bytes: num(cache['bytes currently in the cache']),
      cache_max_bytes: num(cache['maximum bytes configured'])
    };
  };
  T.facts = function (d) {
    var l = [];
    l.push('version:      ' + d.version + ' (' + d.process + ', ' + (d.storage_engine || '?') + ')');
    l.push('role:         ' + d.role + (d.replica_set ? ' of replica set ' + d.replica_set : ''));
    l.push('uptime:       ' + fmtDur(d.uptime_s));
    l.push('connections:  ' + d.connections_current + ' open, ' + d.connections_available + ' available');
    l.push('memory:       ' + d.resident_mb + ' MB resident' + (d.cache_max_bytes ? ', cache ' + fmtBytes(d.cache_used_bytes) + ' of ' + fmtBytes(d.cache_max_bytes) : ''));
    return l;
  };

  C.infokv = C.facts;
  T.infokv = function (d) { return Object.keys(d).map(function (k) { return k + '=' + d[k]; }); };

  // role: one line for the shell (is stopping this member an election?)
  C.role = function () {
    var h = hello();
    return { role: roleOf(h), members: h.hosts ? h.hosts.length : 0, replica_set: h.setName || '' };
  };
  T.role = function (d) { return ['role=' + d.role, 'members=' + d.members, 'set=' + d.replica_set]; };

  // ---- health

  C.health = function () {
    var checks = [];
    function add(level, msg) { checks.push({ level: level, message: msg }); }
    (env.MDB_LOCAL || '').split('\n').forEach(function (ln) {
      var i = ln.indexOf('|');
      if (i > 0) add(ln.substring(0, i), ln.substring(i + 1));
    });
    var ss = server(), h = hello();
    if (!ok(ss)) {
      add('fail', 'cannot read serverStatus' + (ss && ss.error ? ': ' + redact(ss.error) : ''));
      return summarize(checks);
    }
    add('ok', 'MongoDB ' + get(ss, 'version', '?') + ' answers (' + roleOf(h) + ')');
    var up = num(ss.uptime);
    if (up < 300) add('warn', 'restarted recently: up only ' + fmtDur(up));
    else add('ok', 'up ' + fmtDur(up));

    var cur = num(get(ss, 'connections.current', 0)), av = num(get(ss, 'connections.available', 0));
    var cu = pct(cur, cur + av);
    if (cu >= 95) add('fail', 'connections ' + cur + ' of ' + (cur + av) + ' used (' + cu + '%)');
    else if (cu >= 80) add('warn', 'connections ' + cur + ' of ' + (cur + av) + ' used (' + cu + '%)');
    else add('ok', 'connections ' + cur + ' of ' + (cur + av) + ' used (' + cu + '%)');

    var cache = get(ss, 'wiredTiger.cache', null);
    if (cache) {
      var used = num(cache['bytes currently in the cache']), max = num(cache['maximum bytes configured']), dirty = num(cache['tracked dirty bytes in the cache']);
      if (max > 0) {
        var dp = pct(dirty, max), up2 = pct(used, max);
        if (dp >= 20) add('warn', 'WiredTiger cache is ' + dp + '% dirty (writes outpace checkpoints)');
        else if (up2 >= 95) add('warn', 'WiredTiger cache is ' + up2 + '% full (' + fmtBytes(used) + ' of ' + fmtBytes(max) + ')');
        else add('ok', 'WiredTiger cache ' + up2 + '% full, ' + dp + '% dirty');
      }
    }
    var q = get(ss, 'globalLock.currentQueue', null);
    if (q) {
      var tq = num(q.total);
      if (tq >= 50) add('fail', tq + ' operations queued for locks');
      else if (tq >= 10) add('warn', tq + ' operations queued for locks');
      else add('ok', 'lock queue ' + tq);
    }

    // security posture from the running options
    var co = acmd({ getCmdLineOpts: 1 });
    if (ok(co)) {
      var p = co.parsed || {};
      var auth = get(p, 'security.authorization', 'disabled') === 'enabled' || get(p, 'security.keyFile', '') !== '' || get(p, 'security.clusterAuthMode', '') !== '';
      var bind = String(get(p, 'net.bindIp', '127.0.0.1') + (get(p, 'net.bindIpAll', false) ? ',0.0.0.0' : ''));
      var open = bind.split(',').some(function (a) { a = a.trim(); return a !== '' && a !== '127.0.0.1' && a !== 'localhost' && a !== '::1'; });
      if (!auth && open) add('fail', 'authentication is off and mongod listens on ' + bind + ': anyone who can reach the port has full access');
      else if (!auth) add('warn', 'authentication is off (only localhost can connect); enable security.authorization');
      else add('ok', 'authentication is on');
      if (open && get(p, 'net.tls.mode', get(p, 'net.ssl.mode', 'disabled')) === 'disabled') add('warn', 'listening on ' + bind + ' without TLS');
    }

    // disk where the data lives
    var st = cmd(conn.getDB('admin'), { dbStats: 1 });
    if (ok(st) && num(st.fsTotalSize) > 0) {
      var dpu = pct(num(st.fsUsedSize), num(st.fsTotalSize));
      var msg = 'data disk ' + dpu + '% used (' + fmtBytes(st.fsTotalSize - st.fsUsedSize) + ' free)';
      add(dpu >= 97 ? 'fail' : dpu >= 90 ? 'warn' : 'ok', msg);
    }

    // replication
    if (h.setName) {
      var rs = acmd({ replSetGetStatus: 1 });
      if (ok(rs)) {
        var members = rs.members || [], prim = null;
        members.forEach(function (m) { if (m.stateStr === 'PRIMARY') prim = m; });
        if (!prim) add('fail', 'replica set ' + rs.set + ' has no primary');
        var bad = members.filter(function (m) { return num(m.health) !== 1; });
        bad.forEach(function (m) { add('fail', 'member ' + m.name + ' is down' + (m.lastHeartbeatMessage ? ': ' + m.lastHeartbeatMessage : '')); });
        members.forEach(function (m) {
          if (num(m.health) === 1 && ['PRIMARY', 'SECONDARY', 'ARBITER'].indexOf(m.stateStr) < 0) add('warn', 'member ' + m.name + ' is ' + m.stateStr);
          if (prim && m.stateStr === 'SECONDARY' && m.optimeDate && prim.optimeDate) {
            var lag = (new Date(prim.optimeDate) - new Date(m.optimeDate)) / 1000;
            if (lag > 60) add('fail', 'member ' + m.name + ' lags ' + fmtDur(lag));
            else if (lag > 10) add('warn', 'member ' + m.name + ' lags ' + fmtDur(lag));
          }
        });
        if (prim && bad.length === 0) add('ok', 'replica set ' + rs.set + ': ' + members.length + ' members, primary ' + prim.name);
      } else if (denied(rs)) add('warn', 'not authorized to read replica set status');
    }

    // long running operations
    var ops = currentOps(false);
    if (ops) {
      var long = ops.filter(function (o) { return num(o.secs_running) >= 30 && (o.client || o.client_s) && o.appName !== 'ish-mdb'; });
      if (long.length > 0) add('warn', long.length + ' operation(s) running for 30 seconds or more (see: mdb ops)');
      else add('ok', 'no operation running for 30 seconds or more');
    }
    return summarize(checks);
  };
  function summarize(checks) {
    var nf = 0, nw = 0, no = 0;
    checks.forEach(function (c) { if (c.level === 'fail') nf++; else if (c.level === 'warn') nw++; else if (c.level === 'ok') no++; });
    return { status: nf ? 'unhealthy' : nw ? 'warnings' : 'healthy', ok: no, warnings: nw, failures: nf, checks: checks };
  }
  T.health = function (d) {
    var l = d.checks.map(function (c) {
      var tag = c.level === 'ok' ? '[ ok ]' : c.level === 'warn' ? '[warn]' : c.level === 'fail' ? '[FAIL]' : '[info]';
      return '  ' + tag + ' ' + c.message;
    });
    var verdict = d.status === 'unhealthy' ? 'UNHEALTHY' : d.status === 'warnings' ? 'healthy, with warnings' : 'healthy';
    l.push('');
    l.push('MongoDB is ' + verdict + ' (' + d.ok + ' ok, ' + d.warnings + ' warnings, ' + d.failures + ' failures)');
    return l;
  };
  function healthExit(d) { return d.failures > 0 ? 2 : (d.warnings > 0 && flag('--strict')) ? 1 : 0; }

  // ---- perf: two samples, rates per second, plus the gauges that matter

  C.perf = function () {
    var secs = Math.max(1, Math.min(60, parseInt(opt('--sample', '1'), 10) || 1));
    var a = server();
    if (!ok(a)) fail(a.error || 'cannot read serverStatus');
    api.sleep(secs * 1000);
    var b = server();
    if (!ok(b)) b = a;
    var dt = Math.max(0.001, (num(get(b, 'uptimeMillis', 0)) - num(get(a, 'uptimeMillis', 0))) / 1000) || secs;
    if (b === a) dt = secs;
    function rate(path) { return round((num(get(b, path, 0)) - num(get(a, path, 0))) / dt, 1); }
    var ops = {};
    ['insert', 'query', 'update', 'delete', 'getmore', 'command'].forEach(function (k) { ops[k] = rate('opcounters.' + k); });
    var cache = get(b, 'wiredTiger.cache', {});
    var req = num(cache['pages requested from the cache']), rd = num(cache['pages read into cache']);
    var lat = {};
    ['reads', 'writes', 'commands', 'transactions'].forEach(function (k) {
      var l = get(b, 'opLatencies.' + k, null), l0 = get(a, 'opLatencies.' + k, null);
      if (l && l0) {
        var dops = num(l.ops) - num(l0.ops), dlat = num(l.latency) - num(l0.latency);
        lat[k + '_avg_ms'] = dops > 0 ? round(dlat / dops / 1000, 2) : 0;
      }
    });
    var res = {
      sample_seconds: round(dt, 1),
      ops_per_sec: ops,
      network_in_bytes_per_sec: rate('network.bytesIn'),
      network_out_bytes_per_sec: rate('network.bytesOut'),
      connections: { current: num(get(b, 'connections.current', 0)), available: num(get(b, 'connections.available', 0)), total_created: num(get(b, 'connections.totalCreated', 0)) },
      memory_mb: { resident: num(get(b, 'mem.resident', 0)), virtual: num(get(b, 'mem.virtual', 0)) },
      cache: {
        used_bytes: num(cache['bytes currently in the cache']), max_bytes: num(cache['maximum bytes configured']),
        dirty_bytes: num(cache['tracked dirty bytes in the cache']),
        hit_ratio_pct: req > 0 ? round(100 * (1 - rd / req), 2) : null
      },
      queue: { readers: num(get(b, 'globalLock.currentQueue.readers', 0)), writers: num(get(b, 'globalLock.currentQueue.writers', 0)) },
      active_clients: { readers: num(get(b, 'globalLock.activeClients.readers', 0)), writers: num(get(b, 'globalLock.activeClients.writers', 0)) },
      cursors_open: num(get(b, 'metrics.cursor.open.total', 0)),
      cursors_timed_out: num(get(b, 'metrics.cursor.timedOut', 0)),
      page_faults_per_sec: rate('extra_info.page_faults'),
      asserts: { regular: num(get(b, 'asserts.regular', 0)), warning: num(get(b, 'asserts.warning', 0)), user: num(get(b, 'asserts.user', 0)) },
      latency: lat
    };
    return res;
  };
  T.perf = function (d) {
    var l = [];
    var o = d.ops_per_sec;
    l.push('operations/s (sampled over ' + d.sample_seconds + 's)');
    l.push('  insert ' + o.insert + '   query ' + o.query + '   update ' + o.update + '   delete ' + o.delete + '   getmore ' + o.getmore + '   command ' + o.command);
    l.push('network:      ' + fmtBytes(d.network_in_bytes_per_sec) + '/s in, ' + fmtBytes(d.network_out_bytes_per_sec) + '/s out');
    l.push('connections:  ' + d.connections.current + ' open, ' + d.connections.available + ' available, ' + fmtInt(d.connections.total_created) + ' created since start');
    l.push('memory:       ' + d.memory_mb.resident + ' MB resident, ' + d.memory_mb.virtual + ' MB virtual');
    if (d.cache.max_bytes) l.push('cache:        ' + fmtBytes(d.cache.used_bytes) + ' of ' + fmtBytes(d.cache.max_bytes) + ' (' + pct(d.cache.used_bytes, d.cache.max_bytes) + '%), dirty ' + fmtBytes(d.cache.dirty_bytes) + (d.cache.hit_ratio_pct !== null ? ', hit ratio ' + d.cache.hit_ratio_pct + '%' : ''));
    l.push('lock queue:   ' + d.queue.readers + ' readers, ' + d.queue.writers + ' writers waiting; active ' + d.active_clients.readers + 'r/' + d.active_clients.writers + 'w');
    l.push('cursors:      ' + d.cursors_open + ' open, ' + fmtInt(d.cursors_timed_out) + ' timed out since start');
    var lk = Object.keys(d.latency);
    if (lk.length) l.push('latency:      ' + lk.map(function (k) { return k.replace('_avg_ms', '') + ' ' + d.latency[k] + ' ms'; }).join(', ') + ' (average over the sample)');
    l.push('page faults:  ' + d.page_faults_per_sec + '/s');
    l.push('asserts:      ' + d.asserts.regular + ' regular, ' + d.asserts.warning + ' warning, ' + d.asserts.user + ' user (since start)');
    return l;
  };

  // ---- memory

  C.memory = function () {
    var ss = server();
    if (!ok(ss)) fail(ss.error || 'cannot read serverStatus');
    var cache = get(ss, 'wiredTiger.cache', {}), hi = acmd({ hostInfo: 1 });
    var req = num(cache['pages requested from the cache']), rd = num(cache['pages read into cache']);
    return {
      resident_mb: num(get(ss, 'mem.resident', 0)), virtual_mb: num(get(ss, 'mem.virtual', 0)),
      system_memory_mb: num(get(hi, 'system.memSizeMB', 0)), cpu_cores: num(get(hi, 'system.numCores', 0)),
      os: get(hi, 'os.name', '') + ' ' + get(hi, 'os.version', ''),
      cache: {
        used_bytes: num(cache['bytes currently in the cache']), max_bytes: num(cache['maximum bytes configured']),
        dirty_bytes: num(cache['tracked dirty bytes in the cache']),
        pages_read: rd, pages_requested: req,
        hit_ratio_pct: req > 0 ? round(100 * (1 - rd / req), 2) : null,
        pages_evicted: num(cache['unmodified pages evicted']) + num(cache['modified pages evicted']),
        pages_written: num(cache['pages written from cache'])
      },
      tcmalloc_heap_bytes: num(get(ss, 'tcmalloc.generic.heap_size', 0))
    };
  };
  T.memory = function (d) {
    var l = [];
    l.push('system:       ' + d.cpu_cores + ' cores, ' + d.system_memory_mb + ' MB RAM, ' + d.os.trim());
    l.push('process:      ' + d.resident_mb + ' MB resident (' + pct(d.resident_mb, d.system_memory_mb) + '% of RAM), ' + d.virtual_mb + ' MB virtual');
    if (d.cache.max_bytes) {
      l.push('cache:        ' + fmtBytes(d.cache.used_bytes) + ' of ' + fmtBytes(d.cache.max_bytes) + ' (' + pct(d.cache.used_bytes, d.cache.max_bytes) + '%)');
      l.push('  dirty       ' + fmtBytes(d.cache.dirty_bytes) + ' (' + pct(d.cache.dirty_bytes, d.cache.max_bytes) + '% of cache)');
      l.push('  hit ratio   ' + (d.cache.hit_ratio_pct === null ? '-' : d.cache.hit_ratio_pct + '%') + ' (' + fmtInt(d.cache.pages_read) + ' pages read in, ' + fmtInt(d.cache.pages_requested) + ' requested)');
      l.push('  evicted     ' + fmtInt(d.cache.pages_evicted) + ' pages, written ' + fmtInt(d.cache.pages_written));
    }
    if (d.tcmalloc_heap_bytes) l.push('allocator:    heap ' + fmtBytes(d.tcmalloc_heap_bytes));
    return l;
  };

  // ---- connections

  C.connections = function () {
    var ss = server();
    if (!ok(ss)) fail(ss.error || 'cannot read serverStatus');
    var res = {
      current: num(get(ss, 'connections.current', 0)), available: num(get(ss, 'connections.available', 0)),
      total_created: num(get(ss, 'connections.totalCreated', 0)), active: num(get(ss, 'connections.active', 0)),
      by_client: [], by_app: []
    };
    var ops = currentOps(true);
    if (ops) {
      var ips = {}, apps = {};
      ops.forEach(function (o) {
        var c = o.client || o.client_s;
        if (!c || o.appName === 'ish-mdb' && !flag('--all')) return;
        var ip = String(c).replace(/:\d+$/, '');
        ips[ip] = (ips[ip] || 0) + 1;
        var app = o.appName || '(none)';
        apps[app] = (apps[app] || 0) + 1;
      });
      var top = function (m, k) { return Object.keys(m).map(function (x) { var r = { count: m[x] }; r[k] = x; return r; }).sort(function (x, y) { return y.count - x.count; }).slice(0, 10); };
      res.by_client = top(ips, 'client');
      res.by_app = top(apps, 'app');
    } else res.note = 'per-client counts need permission to run $currentOp';
    return res;
  };
  T.connections = function (d) {
    var l = ['open: ' + d.current + '   available: ' + d.available + '   active: ' + d.active + '   created since start: ' + fmtInt(d.total_created)];
    if (d.by_client.length) {
      l.push('', 'by client address');
      l = l.concat(table(['COUNT', 'CLIENT'], d.by_client.map(function (r) { return [r.count, r.client]; }), [0]).map(function (x) { return '  ' + x; }));
      l.push('', 'by application');
      l = l.concat(table(['COUNT', 'APPLICATION'], d.by_app.map(function (r) { return [r.count, r.app]; }), [0]).map(function (x) { return '  ' + x; }));
    } else if (d.note) l.push(d.note);
    return l;
  };

  // ---- locks

  C.locks = function () {
    var ss = server();
    if (!ok(ss)) fail(ss.error || 'cannot read serverStatus');
    var res = {
      queue: { total: num(get(ss, 'globalLock.currentQueue.total', 0)), readers: num(get(ss, 'globalLock.currentQueue.readers', 0)), writers: num(get(ss, 'globalLock.currentQueue.writers', 0)) },
      active_clients: { total: num(get(ss, 'globalLock.activeClients.total', 0)), readers: num(get(ss, 'globalLock.activeClients.readers', 0)), writers: num(get(ss, 'globalLock.activeClients.writers', 0)) },
      resources: [], waiting_ops: []
    };
    var locks = get(ss, 'locks', {});
    Object.keys(locks).forEach(function (res_) {
      var l = locks[res_], acq = l.acquireCount || {}, wait = l.acquireWaitCount || {}, tm = l.timeAcquiringMicros || {};
      var total = 0, waits = 0, micros = 0;
      Object.keys(acq).forEach(function (k) { total += num(acq[k]); });
      Object.keys(wait).forEach(function (k) { waits += num(wait[k]); });
      Object.keys(tm).forEach(function (k) { micros += num(tm[k]); });
      res.resources.push({ resource: res_, acquired: total, waited: waits, wait_pct: pct(waits, total), avg_wait_ms: waits > 0 ? round(micros / waits / 1000, 2) : 0 });
    });
    var ops = currentOps(false);
    if (ops) {
      ops.filter(function (o) { return o.waitingForLock && (o.client || o.client_s); }).slice(0, 20).forEach(function (o) {
        res.waiting_ops.push({ opid: o.opid, op: o.op, ns: o.ns || '', secs_running: num(o.secs_running) });
      });
    }
    return res;
  };
  T.locks = function (d) {
    var l = ['queued: ' + d.queue.total + ' (' + d.queue.readers + ' readers, ' + d.queue.writers + ' writers)   active clients: ' + d.active_clients.total];
    if (d.resources.length) {
      l.push('');
      l = l.concat(table(['RESOURCE', 'ACQUIRED', 'WAITED', 'WAIT%', 'AVG WAIT'], d.resources.map(function (r) {
        return [r.resource, fmtInt(r.acquired), fmtInt(r.waited), r.wait_pct + '%', r.avg_wait_ms + ' ms'];
      }), [1, 2, 3, 4]));
    }
    if (d.waiting_ops.length) {
      l.push('', 'operations waiting for a lock');
      l = l.concat(table(['OPID', 'OP', 'NAMESPACE', 'SECS'], d.waiting_ops.map(function (o) { return [o.opid, o.op, o.ns, o.secs_running]; }), [0, 3]).map(function (x) { return '  ' + x; }));
    }
    return l;
  };

  // ---- current operations

  C.ops = function () {
    var min = parseInt(opt('--min-secs', '0'), 10) || 0, n = parseInt(opt('-n', '20'), 10) || 20;
    var ops = currentOps(false);
    if (!ops) fail('cannot list operations (needs the inprog privilege)');
    var rows = ops.filter(function (o) {
      if (o.appName === 'ish-mdb') return false;
      if (!flag('--all') && !(o.client || o.client_s)) return false;
      return num(o.secs_running) >= min;
    }).sort(function (a, b) { return num(b.secs_running) - num(a.secs_running); });
    var total = rows.length;
    rows = rows.slice(0, n).map(function (o) {
      return {
        opid: o.opid, op: o.op || '', ns: o.ns || '', secs_running: num(o.secs_running), client: o.client || o.client_s || '',
        app: o.appName || '', waiting_for_lock: !!o.waitingForLock, plan: o.planSummary || '', yields: num(o.numYields),
        user: get(o, 'effectiveUsers.0.user', '')
      };
    });
    return { total: total, shown: rows.length, ops: rows };
  };
  T.ops = function (d) {
    if (!d.ops.length) return ['no running operations match'];
    var l = table(['OPID', 'OP', 'NAMESPACE', 'SECS', 'CLIENT', 'USER', 'FLAGS'], d.ops.map(function (o) {
      var f = [];
      if (o.waiting_for_lock) f.push('waiting-lock');
      if (/COLLSCAN/.test(o.plan)) f.push('COLLSCAN');
      return [o.opid, o.op, o.ns, o.secs_running, o.client, o.user, f.join(',')];
    }), [3]);
    l.push('');
    l.push(d.shown + ' of ' + d.total + ' operations shown; stop one with: mdb killop OPID');
    return l;
  };

  // ---- slow operations (profiler, falling back to the in-memory log)

  C.slow = function () {
    var ms = parseInt(opt('--ms', '100'), 10) || 100, n = parseInt(opt('-n', '15'), 10) || 15;
    var pos = positional(), names = pos.length ? pos : (dbNames() || []).filter(function (x) { return ['admin', 'local', 'config'].indexOf(x) < 0; });
    var res = { threshold_ms: ms, databases: [], entries: [], source: 'profiler' };
    var any = false;
    names.forEach(function (name) {
      var db = conn.getDB(name), lvl = cmd(db, { profile: -1 });
      var level = ok(lvl) ? num(lvl.was) : null;
      res.databases.push({ db: name, profiling_level: level, slowms: ok(lvl) ? num(lvl.slowms) : null });
      if (level === 0 || level === null) return;
      var r = cmd(db, { find: 'system.profile', filter: { millis: { $gte: ms } }, sort: { millis: -1 }, limit: n });
      if (!ok(r)) return;
      any = true;
      r.cursor.firstBatch.forEach(function (e) {
        res.entries.push({ db: name, ts: e.ts ? iso(e.ts) : '', op: e.op || '', ns: e.ns || '', millis: num(e.millis), plan: e.planSummary || '', docs_examined: num(e.docsExamined), keys_examined: num(e.keysExamined), returned: num(e.nreturned), user: e.user || '' });
      });
    });
    res.entries.sort(function (a, b) { return b.millis - a.millis; });
    res.entries = res.entries.slice(0, n);
    if (!any || res.entries.length === 0) {
      // the server keeps recent log lines in memory
      var lg = acmd({ getLog: 'global' });
      if (ok(lg) && lg.log) {
        lg.log.forEach(function (line) {
          var js = null, ns = '', dur = 0, plan = '', op = '';
          if (line.charAt(0) === '{') {
            try { js = JSON.parse(line); } catch (e) { js = null; }
            if (js && js.msg === 'Slow query' && js.attr) { ns = js.attr.ns || ''; dur = num(js.attr.durationMillis); plan = js.attr.planSummary || ''; op = js.attr.type || ''; }
          } else {
            var m = /\b(?:command|query|update|remove|insert|getmore)\s+(\S+)\s.*?(\d+)ms$/.exec(line) || null;
            if (m) { ns = m[1]; dur = parseInt(m[2], 10); }
            var pm = /planSummary: (\w+)/.exec(line); if (pm) plan = pm[1];
          }
          if (ns && dur >= ms) res.entries.push({ db: ns.split('.')[0], ts: '', op: op, ns: ns, millis: dur, plan: plan, docs_examined: 0, keys_examined: 0, returned: 0, user: '' });
        });
        if (res.entries.length) {
          res.source = 'log';
          res.entries.sort(function (a, b) { return b.millis - a.millis; });
          res.entries = res.entries.slice(0, n);
        }
      }
    }
    return res;
  };
  T.slow = function (d) {
    var l = [];
    if (!d.entries.length) {
      l.push('no operations slower than ' + d.threshold_ms + ' ms found');
      var off = d.databases.filter(function (x) { return x.profiling_level === 0; });
      if (off.length) l.push('profiling is off for: ' + off.map(function (x) { return x.db; }).join(', ') + ' (turn it on with: mdb profile DB slow ' + d.threshold_ms + ')');
      return l;
    }
    l = table(['MS', 'DATABASE', 'NAMESPACE', 'OP', 'PLAN', 'EXAMINED', 'RETURNED', 'WHEN'], d.entries.map(function (e) {
      return [e.millis, e.db, e.ns, e.op, e.plan, e.source === 'log' ? '-' : e.docs_examined, e.returned || '-', e.ts || '-'];
    }), [0, 5, 6]);
    l.push('');
    l.push('source: ' + (d.source === 'log' ? 'the server log (recent lines), enable the profiler for detail' : 'the database profiler') + '; query documents are never shown');
    return l;
  };

  // ---- replication

  C.repl = function () {
    var rs = acmd({ replSetGetStatus: 1 });
    if (!ok(rs)) {
      if (denied(rs)) return { enabled: null, error: 'not authorized (needs clusterMonitor)' };
      if (rs.code === 76 || /not running with --replSet|NoReplicationEnabled/i.test(rs.error || '')) return { enabled: false };
      if (rs.code === 94 || /no replset config/i.test(rs.error || '')) return { enabled: false, note: 'replSet is set but not initiated' };
      return { enabled: null, error: rs.error || 'replSetGetStatus failed' };
    }
    var prim = null;
    rs.members.forEach(function (m) { if (m.stateStr === 'PRIMARY') prim = m; });
    var res = { enabled: true, set: rs.set, members: [], oplog: null };
    rs.members.forEach(function (m) {
      var lag = prim && m.optimeDate && prim.optimeDate && m.stateStr === 'SECONDARY' ? round((new Date(prim.optimeDate) - new Date(m.optimeDate)) / 1000, 0) : null;
      res.members.push({ name: m.name, state: m.stateStr, health: num(m.health), uptime_s: num(m.uptime), lag_s: lag, ping_ms: m.pingMs === undefined ? null : num(m.pingMs), sync_source: m.syncSourceHost || '', self: !!m.self });
    });
    var local = conn.getDB('local');
    var first = cmd(local, { find: 'oplog.rs', sort: { $natural: 1 }, limit: 1 }), last = cmd(local, { find: 'oplog.rs', sort: { $natural: -1 }, limit: 1 });
    var st = cmd(local, { collStats: 'oplog.rs' });
    if (ok(first) && ok(last) && first.cursor.firstBatch.length && last.cursor.firstBatch.length) {
      var t0 = tsSecs(first.cursor.firstBatch[0].ts), t1 = tsSecs(last.cursor.firstBatch[0].ts);
      res.oplog = { window_hours: round((t1 - t0) / 3600, 1), first: iso(t0 * 1000), last: iso(t1 * 1000), size_bytes: ok(st) ? num(st.maxSize || st.size) : 0, used_bytes: ok(st) ? num(st.size) : 0 };
    }
    return res;
  };
  function tsSecs(ts) {
    if (!ts) return 0;
    if (typeof ts.getHighBits === 'function') return ts.getHighBits();
    if (ts.t !== undefined) return num(ts.t);
    if (ts.high !== undefined) return num(ts.high);
    return 0;
  }
  T.repl = function (d) {
    if (d.enabled === false) return ['not a replica set member' + (d.note ? ' (' + d.note + ')' : '') + ': replication is not enabled'];
    if (d.enabled === null) return ['replication status unavailable: ' + d.error];
    var l = ['replica set ' + d.set];
    l = l.concat(table(['MEMBER', 'STATE', 'HEALTH', 'UPTIME', 'LAG', 'PING', 'SYNCING FROM'], d.members.map(function (m) {
      return [m.name + (m.self ? ' *' : ''), m.state, m.health === 1 ? 'up' : 'DOWN', fmtDur(m.uptime_s), m.lag_s === null ? '-' : m.lag_s + 's', m.ping_ms === null ? '-' : m.ping_ms + ' ms', m.sync_source || '-'];
    }), [3, 4, 5]).map(function (x) { return '  ' + x; }));
    if (d.oplog) l.push('oplog: window ' + d.oplog.window_hours + ' h (' + d.oplog.first + ' to ' + d.oplog.last + '), size ' + fmtBytes(d.oplog.size_bytes) + ', used ' + fmtBytes(d.oplog.used_bytes));
    return l;
  };

  // ---- databases and collections

  C.dbs = function () {
    var r = acmd({ listDatabases: 1 });
    if (!ok(r)) fail(r.error || 'cannot list databases');
    var res = { databases: [], total_size_bytes: num(r.totalSize) };
    r.databases.forEach(function (d) {
      var st = cmd(conn.getDB(d.name), { dbStats: 1 });
      res.databases.push({
        name: d.name, size_on_disk: num(d.sizeOnDisk), collections: ok(st) ? num(st.collections) : 0, objects: ok(st) ? num(st.objects) : 0,
        data_size: ok(st) ? num(st.dataSize) : 0, storage_size: ok(st) ? num(st.storageSize) : 0, indexes: ok(st) ? num(st.indexes) : 0, index_size: ok(st) ? num(st.indexSize) : 0
      });
    });
    res.databases.sort(function (a, b) { return b.size_on_disk - a.size_on_disk; });
    return res;
  };
  T.dbs = function (d) {
    var l = table(['DATABASE', 'ON DISK', 'DATA', 'INDEXES', 'COLLECTIONS', 'DOCUMENTS'], d.databases.map(function (x) {
      return [x.name, fmtBytes(x.size_on_disk), fmtBytes(x.data_size), fmtBytes(x.index_size), x.collections, fmtInt(x.objects)];
    }), [1, 2, 3, 4, 5]);
    l.push('');
    l.push('total on disk: ' + fmtBytes(d.total_size_bytes));
    return l;
  };

  function collNames(db) {
    var r = cmd(db, { listCollections: 1, nameOnly: false, filter: { type: 'collection' } });
    if (!ok(r)) return null;
    return r.cursor.firstBatch.map(function (c) { return c.name; }).filter(function (n) { return !/^system\./.test(n); });
  }
  function collStats(db, name) {
    var d = aggregate(db, name, [{ $collStats: { storageStats: {} } }]);
    if (!d || !d.length) return null;
    return d[0].storageStats || null;
  }

  C.colls = function () {
    var pos = positional(), name = pos[0], n = parseInt(opt('-n', '25'), 10) || 25;
    if (!name) fail('usage: mdb colls DATABASE [-n N] [--all]', 2);
    var db = conn.getDB(name), names = collNames(db);
    if (names === null) fail('cannot list collections of ' + name);
    var rows = [];
    names.forEach(function (c) {
      var s = collStats(db, c);
      if (s) rows.push({ collection: c, count: num(s.count), size: num(s.size), storage_size: num(s.storageSize), avg_obj_size: num(s.avgObjSize), indexes: num(s.nindexes), index_size: num(s.totalIndexSize) });
    });
    rows.sort(function (a, b) { return (b.storage_size + b.index_size) - (a.storage_size + a.index_size); });
    return { database: name, total: rows.length, collections: flag('--all') ? rows : rows.slice(0, n) };
  };
  T.colls = function (d) {
    if (!d.collections.length) return ['no collections in ' + d.database];
    var l = table(['COLLECTION', 'DOCUMENTS', 'DATA', 'STORAGE', 'AVG DOC', 'INDEXES', 'INDEX SIZE'], d.collections.map(function (c) {
      return [c.collection, fmtInt(c.count), fmtBytes(c.size), fmtBytes(c.storage_size), fmtBytes(c.avg_obj_size), c.indexes, fmtBytes(c.index_size)];
    }), [1, 2, 3, 4, 5, 6]);
    if (d.total > d.collections.length) l.push('', d.collections.length + ' of ' + d.total + ' collections shown (largest first); --all shows every one');
    return l;
  };

  C.indexes = function () {
    var pos = positional(), name = pos[0], only = pos[1];
    if (!name) fail('usage: mdb indexes DATABASE [COLLECTION]', 2);
    var db = conn.getDB(name), names = only ? [only] : collNames(db);
    if (names === null) fail('cannot list collections of ' + name);
    names = names.slice(0, 60);
    var res = { database: name, indexes: [], unused: 0, redundant: 0, note: 'usage counters restart with the server; judge "unused" over a representative period' };
    names.forEach(function (c) {
      var us = aggregate(db, c, [{ $indexStats: {} }]) || [];
      var st = collStats(db, c) || {}, sizes = st.indexSizes || {};
      var gi = cmd(db, { listIndexes: c }), specs = ok(gi) ? gi.cursor.firstBatch : [];
      var keys = specs.map(function (s) { return { name: s.name, k: Object.keys(s.key) }; });
      us.forEach(function (u) {
        var spec = specs.filter(function (s) { return s.name === u.name; })[0] || {};
        var ops = num(get(u, 'accesses.ops', 0)), flags = [];
        if (spec.unique) flags.push('unique');
        if (spec.expireAfterSeconds !== undefined) flags.push('ttl');
        if (spec.sparse) flags.push('sparse');
        if (spec.partialFilterExpression) flags.push('partial');
        var unused = ops === 0 && u.name !== '_id_' && !spec.unique;
        var me = keys.filter(function (x) { return x.name === u.name; })[0];
        var redundant = false;
        if (me && u.name !== '_id_' && !spec.unique) {
          redundant = keys.some(function (o) { return o.name !== u.name && o.k.length > me.k.length && me.k.every(function (f, i) { return o.k[i] === f; }); });
        }
        if (unused) { flags.push('UNUSED'); res.unused++; }
        if (redundant) { flags.push('PREFIX-OF-ANOTHER'); res.redundant++; }
        res.indexes.push({ collection: c, name: u.name, key: JSON.stringify(u.key || spec.key || {}), ops: ops, since: get(u, 'accesses.since', null) ? iso(u.accesses.since) : '', size_bytes: num(sizes[u.name]), flags: flags });
      });
    });
    res.indexes.sort(function (a, b) { return b.size_bytes - a.size_bytes; });
    return res;
  };
  T.indexes = function (d) {
    if (!d.indexes.length) return ['no indexes found in ' + d.database];
    var l = table(['COLLECTION', 'INDEX', 'KEY', 'USES', 'SIZE', 'SINCE', 'FLAGS'], d.indexes.map(function (i) {
      return [i.collection, i.name, i.key, fmtInt(i.ops), fmtBytes(i.size_bytes), i.since || '-', i.flags.join(',')];
    }), [3, 4]);
    l.push('');
    l.push(d.unused + ' unused, ' + d.redundant + ' index(es) that are a prefix of another. ' + d.note + '.');
    return l;
  };

  // ---- users, roles, effective options

  C.users = function () {
    var r = acmd({ usersInfo: { forAllDBs: true } });
    if (!ok(r)) {
      if (denied(r)) fail('not authorized to list users (needs viewUser on the admin database)', 3);
      fail(r.error || 'cannot list users');
    }
    return {
      users: r.users.map(function (u) {
        return { user: u.user, db: u.db, roles: (u.roles || []).map(function (x) { return x.role + '@' + x.db; }), mechanisms: u.mechanisms || [] };
      })
    };
  };
  T.users = function (d) {
    if (!d.users.length) return ['no users defined (with authentication on, create the first user from localhost)'];
    return table(['USER', 'DATABASE', 'ROLES', 'MECHANISMS'], d.users.map(function (u) { return [u.user, u.db, u.roles.join(', '), u.mechanisms.join(',')]; }));
  };

  C.roles = function () {
    var names = dbNames() || ['admin'], res = { roles: [] };
    if (names.indexOf('admin') < 0) names.push('admin');
    names.forEach(function (n) {
      var r = cmd(conn.getDB(n), { rolesInfo: 1, showBuiltinRoles: flag('--builtin'), showPrivileges: false });
      if (!ok(r)) return;
      r.roles.forEach(function (x) { res.roles.push({ role: x.role, db: x.db, builtin: !!x.isBuiltin, inherits: (x.roles || []).map(function (y) { return y.role + '@' + y.db; }) }); });
    });
    return res;
  };
  T.roles = function (d) {
    if (!d.roles.length) return ['no custom roles (use --builtin to list the built-in ones)'];
    return table(['ROLE', 'DATABASE', 'BUILTIN', 'INHERITS'], d.roles.map(function (r) { return [r.role, r.db, r.builtin ? 'yes' : 'no', r.inherits.join(', ')]; }));
  };

  var SECRET = /pass(word|phrase)?$|secret|token|certificatekeyfilepassword/i;
  function flatten(o, prefix, outm) {
    Object.keys(o || {}).forEach(function (k) {
      var v = o[k], p = prefix ? prefix + '.' + k : k;
      if (v && typeof v === 'object' && !Array.isArray(v)) flatten(v, p, outm);
      else outm[p] = SECRET.test(k) ? '<redacted>' : Array.isArray(v) ? v.join(',') : String(v);
    });
    return outm;
  }
  C.opts = function () {
    var r = acmd({ getCmdLineOpts: 1 });
    if (!ok(r)) fail(r.error || 'cannot read options');
    return { options: flatten(r.parsed, '', {}) };
  };
  T.opts = function (d) {
    var k = Object.keys(d.options).sort();
    return k.length ? k.map(function (x) { return x + ' = ' + d.options[x]; }) : ['no options were reported'];
  };

  // ---- the two actions that change something

  C.killop = function () {
    var id = positional()[0];
    if (!id) fail('usage: mdb killop OPID', 2);
    var op = /^\d+$/.test(id) ? parseInt(id, 10) : id;
    var r = acmd({ killOp: 1, op: op });
    if (!ok(r)) fail(r.error || 'killOp failed');
    return { killed: String(id), info: r.info || '' };
  };
  T.killop = function (d) { return ['mdb: asked the server to kill operation ' + d.killed + (d.info ? ' (' + d.info + ')' : '')]; };

  C.profile = function () {
    var pos = positional(), name = pos[0], lvl = pos[1];
    if (!name) fail('usage: mdb profile DATABASE [off|slow [MS]|all]', 2);
    var db = conn.getDB(name), before = cmd(db, { profile: -1 });
    if (!ok(before)) fail(before.error || 'cannot read profiling level');
    if (!lvl) return { database: name, level: num(before.was), slowms: num(before.slowms), changed: false };
    var n = lvl === 'off' ? 0 : lvl === 'slow' ? 1 : lvl === 'all' ? 2 : -1;
    if (n < 0) fail('profile level must be off, slow or all', 2);
    var c = { profile: n };
    var ms = pos[2];
    if (ms !== undefined) c.slowms = parseInt(ms, 10);
    var r = cmd(db, c);
    if (!ok(r)) fail(r.error || 'cannot change profiling level');
    return { database: name, level: n, slowms: ms !== undefined ? c.slowms : num(before.slowms), previous_level: num(before.was), changed: true };
  };
  T.profile = function (d) {
    var names = ['off', 'slow', 'all'];
    return [d.database + ': profiling ' + names[d.level] + ' (slow threshold ' + d.slowms + ' ms)' + (d.changed ? ', was ' + names[d.previous_level] : '')];
  };

  // ---------------------------------------------------------------- main --

  var name = env.MDB_CMD;
  if (!C[name]) { out('mdb: internal: unknown command ' + name); api.exit(2); return; }
  var data;
  try {
    connect();
    data = C[name]();
  } catch (e) {
    if (e && e.message === 'exit') return;
    var msg = redact(e && e.message ? e.message : String(e));
    if (name === 'health') {
      // still report what the shell found locally, then the connection failure
      var checks = [];
      (env.MDB_LOCAL || '').split('\n').forEach(function (ln) {
        var i = ln.indexOf('|');
        if (i > 0) checks.push({ level: ln.substring(0, i), message: ln.substring(i + 1) });
      });
      checks.push({ level: 'fail', message: 'cannot connect to the database: ' + msg });
      data = summarize(checks);
    } else {
      out('mdb: ' + msg);
      api.exit(3);
      return;
    }
  }
  if (asJson) out(JSON.stringify(data));
  else T[name](data).forEach(out);
  if (name === 'health') api.exit(healthExit(data));
}

if (typeof process !== 'undefined' && process.env && process.env.MDB_CMD && typeof Mongo !== 'undefined') {
  mdbMain(process.env, {
    Mongo: Mongo,
    print: print,
    sleep: sleep,
    exit: function (c) { process.exit(c); }
  });
}
if (typeof module !== 'undefined' && module.exports) module.exports = mdbMain;
