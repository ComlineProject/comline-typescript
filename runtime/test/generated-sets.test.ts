// Exercises a connection per set: the packages from `generated/sets/` and
// `generated/sets_own_wire/`, written by `comline-codegen-typescript`'s
// `generated_sets_match_the_runtime_test_fixtures` test. `Chat` (0) is in the
// sets `admin` and `public`, `Admin` (2) and the client's `Alerts` (3) in
// `admin`, and the client's `Events` (1) in `public`. In `sets_own_wire`,
// `admin` runs on `json@1` and `public` on `comline.packed@1`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { duplex, JsonCodec, PackedCodec, RuntimeError, type Peer } from "../src/index.js";
import * as admin_connection from "./generated/sets_own_wire/admin_connection.js";
import * as public_connection from "./generated/sets_own_wire/public_connection.js";
import { ChatSender, EventsSender, type Chat, type Events } from "./generated/sets_own_wire/conformance.js";
import { AdminSender, AlertsSender, type Admin, type Alerts } from "./generated/sets_own_wire/conformance/admin.js";
import * as shared_admin from "./generated/sets/admin_connection.js";
import * as shared_public from "./generated/sets/public_connection.js";

const chat: Chat = {
  async send(_peer: Peer, { n }): Promise<number> {
    return n + 1;
  },
  async leave(): Promise<void> {},
};

const unavailable = (expected: object) => (e: unknown) => {
  assert.ok(e instanceof RuntimeError && e.is("unavailable"), String(e));
  assert.deepEqual(e.unavailable, expected);
  return true;
};

test("each set is served and dialled on its own wire, with the protocol they share", async () => {
  assert.ok(admin_connection.Format instanceof JsonCodec);
  assert.ok(public_connection.Format instanceof PackedCodec);

  const kicked: number[] = [];
  const admin: Admin = {
    async kick(_peer, { user }): Promise<void> {
      kicked.push(user);
    },
    async ban(): Promise<void> {},
  };
  {
    let heard: (code: number) => void;
    const raised = new Promise<number>((resolve) => (heard = resolve));
    const alerts: Alerts = {
      async raised(_peer, { code }): Promise<void> {
        heard(code);
      },
    };
    const [dialler, acceptor] = duplex();
    const served = admin_connection.accept(acceptor, { chat, admin });
    const conn = await admin_connection.connect(dialler, { alerts });
    const server = await served;
    await new AdminSender(conn).kick({ user: 7 });
    // Answered after the call before it, so that one has been handled.
    assert.equal(await new ChatSender(conn).send({ n: 4 }), 5);
    assert.deepEqual(kicked, [7]);
    await new AlertsSender(server).raised({ code: 3 });
    assert.equal(await raised, 3);
    dialler.close();
    await server.closed;
  }
  {
    const events: Events = {
      async shown(_peer, { n }): Promise<boolean> {
        return n > 0;
      },
    };
    const [dialler, acceptor] = duplex();
    const served = public_connection.accept(acceptor, { chat });
    const conn = await public_connection.connect(dialler, { events });
    const server = await served;
    assert.equal(await new ChatSender(conn).send({ n: 4 }), 5);
    assert.equal(await new EventsSender(server).shown({ n: 1 }), true);
    dialler.close();
    await server.closed;
  }
});

test("a call on the connection of a set its protocol isn't in is never sent", async () => {
  const [dialler, acceptor] = duplex();
  const served = public_connection.accept(acceptor, { chat });
  const conn = await public_connection.connect(dialler);
  const server = await served;
  // One-way: nothing would answer it, so only a local check can say so.
  await assert.rejects(
    new AdminSender(conn).kick({ user: 1 }),
    unavailable({ protocol: "conformance::admin::Admin", function: "kick", refused: "unknown_protocol" }),
  );
  assert.equal(await new ChatSender(conn).send({ n: 4 }), 5);
  dialler.close();
  await server.closed;
});

test("two sets on different wires don't connect, and the handshake says so", async () => {
  const [dialler, acceptor] = duplex();
  const [server, client] = await Promise.allSettled([
    public_connection.accept(acceptor, { chat }),
    admin_connection.connect(dialler),
  ]);
  for (const end of [server, client]) {
    assert.ok(end.status === "rejected" && end.reason instanceof RuntimeError, end.status);
  }
});

test("a client of one set keeps what the endpoint of another on its wire shares", async () => {
  const [dialler, acceptor] = duplex();
  const served = shared_public.accept(acceptor, { chat });
  const conn = await shared_admin.connect(dialler, { alerts: { async raised() {} } });
  const server = await served;
  assert.equal(await new ChatSender(conn).send({ n: 4 }), 5);
  await assert.rejects(
    new AdminSender(conn).kick({ user: 1 }),
    unavailable({ protocol: "conformance::admin::Admin", function: "kick", refused: "unknown_protocol" }),
  );
  dialler.close();
  await server.closed;
});
