# all-uncensored-ai (MIT)

Upstream: https://github.com/51bodila/all-uncensored-ai (cloned read-only for study, not vendored; its install scripts are never run).

Ideas and small pieces of logic reimplemented in Rust in `crates/pm-local`:

- hardware budget rules: dGPU VRAM summed per vendor, a desktop VRAM reserve (about 1 GB Windows / 0.5 GB Linux),
  a GPU under 4 GB counts as CPU mode, CPU-only runs may use 60% of RAM (`recommend::budget`);
- fit classes (fits / slow = VRAM + 50% RAM / no), disk needs file size + 5 GB;
- `num_ctx` choice: the largest of 64K / 32K / 16K / 8K whose KV cache fits (`recommend::suggest_num_ctx`);
- Modelfile layout `FROM` + `PARAMETER num_ctx` and the note that Ollama's default context is only 4096 tokens on small GPUs (`tune`);
- the opt-in community "uncensored" list entries (Hugging Face GGUF repos listed in its `data/models.json`).

Policy in Polymind: those community models are an explicit opt-in category (setting `local.showUncensored`, off by default),
never a default or a recommendation of any other category.

## License text

MIT License

Copyright (c) 2026 51bodila

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
