# Security Policy

## Which Versions Get Fixes

The latest release gets security fixes. Nothing is released yet.

## Reporting a Problem

Please use GitHub's private reporting: on this repository's **Security** tab, choose **Report a vulnerability**. Don't open a public issue for anything that someone could exploit.

Say what you found, in which version, and how to see it happen. If you know of anyone already using it against people, say so first.

## What Happens Next

1. We confirm the problem, or say why we don't think it is one.
2. We fix it in private, and add a test that fails without the fix.
3. We publish a release with the fix, and a security advisory in this repository that says which versions are affected and what to do.
4. We credit you in the advisory, if you want that.

We keep no list of the people who run the server, so the advisory is how they learn of a problem. You can have GitHub tell you: choose **Watch**, **Custom**, and **Security alerts**.

## What the Server Promises

The [protocol](protocol/protocol.md#security) lists each threat and what answers it. In short:

- It only reads sensors. No request changes anything in the home.
- Everything it sends is encrypted, even on the same machine.
- An app gets in only with a pairing code that the server made for it. No password comes with the server.
- It closes connections from outside the home network until its owner lets them in.
