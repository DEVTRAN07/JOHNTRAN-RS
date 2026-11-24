"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const avatarUrl = require("../core/runtime/avatarUrl");

test("UID-scoped avatar lookup matches nested Zalo user records", () => {
  const uid = "avatar-user-12345";
  const avatar = "https://cdn.example/avatar-user.jpg";
  const response = {
    data: {
      users: [
        { userId: "different-user", avatar: "https://cdn.example/wrong.jpg" },
        { user_id: uid + "_0", avatar: { href: avatar } }
      ]
    }
  };

  assert.equal(avatarUrl.pickAvatarByUid(response, uid), avatar);
  assert.equal(avatarUrl.__test.pickAvatarByUidFallback(response, uid), avatar);
});

test("UID-scoped avatar lookup refuses avatars belonging to a different user", () => {
  const wanted = "wanted-member-123";
  const wrong = "wanted-member-1234";
  const response = {
    data: {
      [wrong + "_0"]: {
        userId: wrong,
        avatar: "https://cdn.example/not-the-requested-user.jpg"
      }
    }
  };

  assert.equal(avatarUrl.pickAvatarByUid(response, wanted), "");
  assert.equal(avatarUrl.__test.pickAvatarByUidFallback(response, wanted), "");
});

test("dedicated single-user avatar endpoint can return an unscoped avatar", () => {
  const response = {
    data: { avatarUrl: "https://cdn.example/single-user-avatar.jpg" }
  };
  const expected = "https://cdn.example/single-user-avatar.jpg";
  assert.equal(avatarUrl.pickAvatarByUid(response, "requested-user"), expected);
  assert.equal(avatarUrl.__test.pickAvatarByUidFallback(response, "requested-user"), expected);
});

test("explicit user records never leak nested avatars from a different UID", () => {
  const response = {
    user: {
      userId: "another-user",
      profile: { avatar: "https://cdn.example/another-user.jpg" }
    },
    avatarUrl: "https://cdn.example/unscoped.jpg"
  };
  assert.equal(avatarUrl.pickAvatarByUid(response, "requested-user"), "");
  assert.equal(avatarUrl.__test.pickAvatarByUidFallback(response, "requested-user"), "");
});

test("avatar lookup follows safe response envelopes when an SDK accessor throws", () => {
  const response = { data: { avatarUrl: "https://cdn.example/accessor-safe.jpg" } };
  Object.defineProperty(response, "avatarUrl", {
    enumerable: true,
    get() { throw new Error("SDK avatar accessor unavailable"); }
  });
  assert.equal(
    avatarUrl.pickAvatarByUid(response, "requested-user"),
    "https://cdn.example/accessor-safe.jpg"
  );
});

test("avatar lookup falls back safely for circular or non-JSON SDK objects", () => {
  const circular = { data: {} };
  circular.data.self = circular;
  circular.data["requested-user_0"] = {
    avatar: "https://cdn.example/circular-safe.jpg"
  };

  assert.equal(
    avatarUrl.pickAvatarByUid(circular, "requested-user"),
    "https://cdn.example/circular-safe.jpg"
  );
});

test("Rust avatar parser matches the JavaScript reference for varied payloads", t => {
  const previous = process.env.JT_RUST_AVATAR_URLS;
  process.env.JT_RUST_AVATAR_URLS = "1";
  try {
    const diagnostics = avatarUrl.getNativeDiagnostics?.();
    if (!diagnostics?.active) {
      t.skip("Rust avatar parser addon is not built");
      return;
    }

    const fixtures = [
    {
      uid: "member-00001",
      response: {
        data: {
          avatars: [
            { userId: "other-user", avatar: "https://cdn.example/wrong.jpg" },
            { uid: "member-00001_0", avatar_url: "https://cdn.example/member.jpg" }
          ]
        }
      }
    },
    {
      uid: "member-00002",
      response: {
        data: {
          "member-00002_0": {
            profilePicture: { url: "https://cdn.example/member-two.jpg" }
          }
        }
      }
    },
    {
      uid: "member-00003",
      response: {
        users: [
          { user_id: "unrelated", avatar: "https://cdn.example/unrelated.jpg" },
          { userId: "member-00003", avatar: "https://cdn.example/member-three.jpg" }
        ]
      }
    },
    {
      uid: "member-00004",
      response: { avatar: { href: "https://cdn.example/single.jpg" } }
    },
    {
      uid: "member-00005",
      response: {
        record: {
          userId: "different-user",
          profile: { avatar: "https://cdn.example/blocked.jpg" }
        },
        fallback: { avatarUrl: "https://cdn.example/not-safe.jpg" }
      }
    },
    { uid: "member-00006", response: "https://cdn.example/direct.jpg" },
    { uid: "member-00007", response: { avatar: "file:///tmp/not-http.png" } },
    { uid: " ", response: { avatar: "https://cdn.example/no-uid.jpg" } }
  ];

    for (const fixture of fixtures) {
      assert.equal(
        avatarUrl.pickAvatarByUid(fixture.response, fixture.uid),
        avatarUrl.__test.pickAvatarByUidFallback(fixture.response, fixture.uid),
        "native and JavaScript avatar lookup must agree for " + fixture.uid
      );
    }
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_AVATAR_URLS;
    else process.env.JT_RUST_AVATAR_URLS = previous;
  }
});
