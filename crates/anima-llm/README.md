<!-- SPDX-License-Identifier: MIT -->

# anima-llm

Streaming chat for OpenAI-compatible services and local servers. To use a model
from another vendor, select `openai-compatible`, enter the endpoint's base URL
and API key, and use the model ID supplied by that endpoint. The model name
does not select a different protocol. On-device engines do not use this HTTP
client.

See [`src/lib.rs`](src/lib.rs) for credential requirements, endpoint caveats,
and how the registry distinguishes HTTP providers from on-device engines.
