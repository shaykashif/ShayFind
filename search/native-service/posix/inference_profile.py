"""Development only. Measure pinned MiniLM on generated tokens without any queries."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from time import perf_counter

os.environ["OPENBLAS_NUM_THREADS"] = "1"
import numpy as np
import onnxruntime as ort

from stage import verified_beta


def run():
    def setup(threads, arena, spin):
        options = ort.SessionOptions()
        options.intra_op_num_threads = threads
        options.inter_op_num_threads = 1
        options.add_session_config_entry("session.intra_op.allow_spinning", str(int(spin)))
        options.enable_cpu_mem_arena = arena
        return ort.InferenceSession(data, options, providers=["CPUExecutionProvider"])

    with verified_beta() as tar:
        data = tar.extractfile("ShayFind/models/search/mini/model_quantized.onnx").read()
    print("ORT", ort.__version__, "logical CPUs", os.cpu_count(), flush=True)
    configs = [(1, 5, False, False), (1, 5, True, False), (1, 5, True, True),
               (1, 4, True, False), (1, 3, True, False), (1, 2, True, False),
               (1, 1, True, False), (2, 1, True, False), (3, 1, True, False),
               (4, 1, True, False), (2, 2, True, False), (1, 5, False, False)]
    rng = np.random.default_rng(1337)
    for shape, total in [((12, 160), 12), ((1, 58), 120)]:
        ids = rng.integers(100, 21000, shape, dtype=np.int64)
        inputs = dict(input_ids=ids, attention_mask=np.ones_like(ids), token_type_ids=np.zeros_like(ids))
        print("Batch", shape, flush=True)
        reference = None
        for workers, threads, arena, spin in configs:
            models = [setup(threads, arena, spin) for _ in range(workers)]
            digest = hashlib.sha256(models[0].run(None, inputs)[0].tobytes()).hexdigest()
            reference = reference or digest

            def work(model):
                for _ in range(total // workers):
                    model.run(None, inputs)
            with ThreadPoolExecutor(workers) as pool:
                timings = []
                for _ in range(2):
                    t = perf_counter()
                    list(pool.map(work, models))
                    timings.append(round(1000 * (perf_counter() - t) / total, 2))
            print(f"{workers} x {threads} threads  arena={int(arena)} spin={int(spin)}  "
                  f"equal={reference == digest}  ms per batch {timings}", flush=True)
            del models


if __name__ == "__main__":
    run()
