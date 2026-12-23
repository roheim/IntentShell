// A stand-in for mongosh used by tests/mongodb_module_tests.rs. It is run as
//   node fake-mongosh.js --quiet --nodb --norc /path/to/mdb.js
// and answers the database commands from $FAKE_MDB_DIR/db.json, so mdb.js (the
// real file) runs end to end without a server. Everything it is asked is logged
// to $FAKE_MDB_DIR/mongosh.log, which the tests read to check what was sent
// (and, above all, what was never put on a command line).
'use strict';
const fs = require('fs');
const vm = require('vm');

const dir = process.env.FAKE_MDB_DIR;
const argv = process.argv.slice(2);
const file = argv[argv.length - 1];
const state = JSON.parse(fs.readFileSync(dir + '/db.json', 'utf8'));
const log = (o) => fs.appendFileSync(dir + '/mongosh.log', JSON.stringify(o) + '\n');
log({ argv: argv, cmd: process.env.MDB_CMD, args: process.env.MDB_ARGS });

function lookup(key) {
  return Object.prototype.hasOwnProperty.call(state.answers, key) ? JSON.parse(JSON.stringify(state.answers[key])) : undefined;
}

let serverStatusCalls = 0;

class FakeDB {
  constructor(conn, name) { this.conn = conn; this.name = name; }
  auth(user, pwd) {
    log({ auth: user, db: this.name });
    if (state.auth && (state.auth.user !== user || state.auth.password !== pwd)) throw new Error('Authentication failed.');
    this.conn.authed = true;
    return { ok: 1 };
  }
  runCommand(c) {
    const key = Object.keys(c)[0];
    if (state.auth && !this.conn.authed) return { ok: 0, code: 13, error: 'command ' + key + ' requires authentication' };
    if (['killOp', 'profile'].includes(key) && !(key === 'profile' && c.profile === -1)) log({ action: key, command: c, db: this.name });
    let r;
    if (key === 'aggregate') {
      const stage = Object.keys(c.pipeline[0])[0];
      const docs = lookup(this.name + '.aggregate.' + stage + '.' + c.aggregate) || lookup('aggregate.' + stage + '.' + c.aggregate) || lookup('aggregate.' + stage);
      if (docs === undefined) return { ok: 0, code: 40324, error: 'Unrecognized pipeline stage name: ' + stage };
      return { ok: 1, cursor: { firstBatch: docs, id: 0 } };
    }
    if (key === 'serverStatus') {
      serverStatusCalls++;
      r = (serverStatusCalls > 1 && lookup('serverStatus.second')) || lookup('serverStatus');
    } else {
      r = lookup(this.name + '.' + key) || lookup(key);
    }
    if (r === undefined) return { ok: 0, code: 59, error: 'no such command: ' + key };
    if (r.ok === undefined) r.ok = 1;
    return r;
  }
}

class FakeMongo {
  constructor(uri) {
    log({ uri: uri });
    if (state.connect_error) throw new Error(state.connect_error.replace('%URI%', uri));
    this.authed = false;
    const m = /^mongodb:\/\/([^:@\/]+):([^@\/]*)@/.exec(uri);
    if (m) {
      if (state.auth && (state.auth.user !== m[1] || decodeURIComponent(m[2]) !== state.auth.password)) throw new Error('Authentication failed.');
      this.authed = true;
    }
  }
  getDB(name) { return new FakeDB(this, name); }
}

let exitCode = 0;
const sandbox = {
  Mongo: FakeMongo,
  print: (s) => process.stdout.write(String(s) + '\n'),
  sleep: () => {},
  process: { env: process.env, exit: (c) => { process.stdout.write('', () => process.exit(c)); } },
  JSON, Date, Math, Object, Array, Number, String, RegExp, Error, parseInt, isNaN, encodeURIComponent, decodeURIComponent,
};
sandbox.global = sandbox;
vm.createContext(sandbox);
vm.runInContext(fs.readFileSync(file, 'utf8'), sandbox, { filename: file });
