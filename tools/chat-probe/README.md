# Chat probe

Run `tools/run-java.sh tools/chat-probe/ChatProbe.java "$work"` with a fresh directory outside the repository. Set `GLOWBERRY_CHAT_PROBE="$work/vanilla.tsv"` for `cargo test -p glowberry-server --lib signed_chat`. Each recording creates a disposable authority and profile, then uses the vanilla signing input and packet codecs. Keep the recording outside the checkout.

Two connections see the session update, a signed message and a signed emote acknowledging that message. The replay compares their packet bodies, allowing the sender name compound to use any NBT field order. It also checks the acknowledgement, deletion and configuration reset codecs. The regular tests use separate synthetic OpenSSL inputs in `chat-inputs.tsv`. Neither set contains a private key.

To test the version 1 access token exchange, point `GLOWBERRY_CHAT_TEST_CERTIFICATE` at a disposable RSA PKCS#12 file with password `test` and run `cargo test -p glowberry-server --lib local_certificate_grant`. The test replaces the token endpoint with a loopback listener before requesting a token.

For offline play, run `tools/azbot/run-e2e.sh chat <server> <bot>`. The operator sends public and private messages and the other player switches to commands only, replies and triggers the chat limit.
