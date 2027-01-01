[← Back to the start](../README.md)

# Does it find the right memory?

We gave one model the same questions twice: once with the passages opensecond-memory found, once with those from plain keyword search (BM25). Over ten public memory exams and 280 questions, it got **206 right with opensecond-memory and 161 with keyword search**.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="readme/results-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="readme/results-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="readme/results-dark.svg">
    <img src="readme/results-light.svg" width="1000" alt="Answers judged right, opensecond-memory against BM25, on ten exams. A clear lead on LongMemEval-M, LongMemEval-S and LoCoMo. Ahead on few questions on BEAM-100K, PersonaMem-v2, AMA-Bench, HaluMem, EverMemBench and BABILong 16K. A tie on MemoryAgentBench. All numbers are in the table below.">
  </picture>
</p>

We ran this ourselves, on December 30, 2026, with the embedding model and the reranker on and before the 4B model joined. We asked 20 to 40 questions from each exam. Three of the leads are unlikely to be luck (p < 0.02); read the others as hints. The [full report](https://opensecond.github.io/eval/) has every run and how it was graded.

<details>
<summary><b>The numbers, and how they were measured</b></summary>

<br>

| Exam | Questions | opensecond-memory | BM25 | Won / lost | p |
| --- | ---: | ---: | ---: | ---: | ---: |
| LongMemEval-M (1.5M tokens per question) | 20 | **80.0%** | 45.0% | 7 / 0 | 0.016 |
| LongMemEval-S | 40 | **87.5%** | 57.5% | 13 / 1 | 0.002 |
| LoCoMo, categories 1 to 4 | 40 | **92.5%** | 70.0% | 9 / 0 | 0.004 |
| BEAM-100K | 20 | **30.0%** | 10.0% | 5 / 1 | 0.22 |
| PersonaMem-v2 | 40 | **72.5%** | 57.5% | 8 / 2 | 0.11 |
| AMA-Bench | 20 | **65.0%** | 55.0% | 3 / 1 | 0.63 |
| HaluMem, medium | 40 | **90.0%** | 82.5% | 3 / 0 | 0.25 |
| EverMemBench | 20 | **50.0%** | 45.0% | 1 / 0 | 1 |
| BABILong 16K | 20 | **80.0%** | 75.0% | 1 / 0 | 1 |
| MemoryAgentBench | 20 | 40.0% | 40.0% | 0 / 0 | 1 |

- *Won / lost* counts the questions that only one of the two got right. *p* is an exact two-sided sign test on those, not corrected for looking at ten exams.
- Both sides used the same reader model, GPT-6.3 Astra. A separate thread of the same model graded the answers without knowing which side wrote them.
- opensecond-memory passed the reader as much text as BM25 or less on every exam but one.
- On PersonaMem-v2, a local 3B model also pulled out traits that people only hint at.
- It was our tenth run on these exams, with improvements in between, so a fresh exam may be less kind.
- The report also covers two exams of our own making, left out here. Measured at commit `b834ba2`.

</details>
