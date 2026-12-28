# Aster OCR startup benchmark

12 December 2026 · Three-page maths PDF · 11 live Modal engines

Times are seconds from import. Ready measures the first successful health check. First page is the earliest completed page, in any order. Repeat uses the same PDF with a fresh local cache immediately after the first conversion.

| Engine | Ready | First page | All 3 | Repeat, first page | Repeat, all 3 |
|---|---:|---:|---:|---:|---:|
| Indra | 3.5 | 9.5 | 10.0 | 3.0 | 3.4 |
| OCRia-nano | 5.4 | 11.8 | 15.1 | 4.7 | 6.9 |
| OXR | 114.5 | 122.2 | 124.9 | 4.0 | 6.3 |
| GLM-OCR | 134.3 | 147.2 | 150.4 | 8.8 | 11.8 |
| PaddleOCR-VL | 130.5 | 151.0 | 151.9 | 5.3 | 6.3 |
| Nanonets-OCR-s | 1.0 | 61.1 | 156.0 | 60.2 | 157.0 |
| Xiaomi | 147.8 | 156.5 | 159.3 | 8.8 | 11.8 |
| Surya | 7.3 | 16.9 | 174.2 | 10.8 | 11.7 |
| LightOnOCR | 124.1 | 171.0 | 196.0 | 47.3 | 72.4 |
| Chandra | 165.9 | 223.5 | 238.8 | 55.9 | 71.2 |
| Unlimited-OCR-2 | 327.5 | 397.8 | 402.6 | 17.7 | 18.2 |

## Reading the results

- Nanonets already had a running container. The other ten apps reported zero tasks before the test. A scaled-down app can restore from a snapshot or initialize from scratch.
- Surya restored a snapshot and completed two pages by 17.9 seconds. Modal logged another snapshot build during the third page. Readiness alone understated the wait.
- All first runs started together. GPU availability, network contention and worker assignment can affect timing. One pair per engine describes this run only.
- Each trial used an isolated Aster home and the release binary. The runner uploaded `cloud/fixtures/maths-3p.pdf`, immediately requested pages 1–3 and polled progress about every 100 ms. No manual reading time was included.
- The CSV includes a basic text check. For each page, it counts matching occurrences of ASCII words at least four letters long against pdftotext, ignoring case, tags and order. The percentage is pooled over 1,117 reference occurrences. It cannot grade math, order, figures or table structure.
- There is no matched run with the old idle window or prewarming disabled. These timings measure the current configuration and cannot isolate savings from either change.
- All 66 page reads returned nonempty Markdown without truncation flags or client retries.
- Modal still listed the same workers 275 seconds after Indra finished, 266 seconds after OCRia and 157 seconds after OXR. No additional health checks were sent to those engines by this test.
- Through 15:50 UTC the combined app-level billing increase was $1.16. This is provisional. It can include unrelated traffic and excludes any charges that had yet to post, including remaining idle time.
