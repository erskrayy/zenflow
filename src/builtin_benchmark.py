"""Embedded unprivileged workload. Standard library only; no settings writes."""
import argparse
from array import array
import ctypes as ct
import ctypes.util
import hashlib
import json
import math
import os
import sys
import threading
import time


def verify_matrix(output, rows, columns):
    n = len(rows)
    if len(columns) != n or len(output) != n * n:
        raise ValueError('GPU result has an invalid size')
    # A(i,k)=rows[i], B(k,j)=columns[j], column-major storage.
    # Dyadic inputs make these sums exactly representable in float32.
    for j, column in enumerate(columns):
        for i, row in enumerate(rows):
            if output[j * n + i] != n * row * column:
                raise ValueError('GPU result is incorrect; refusing a performance score')


def score(cpu_count, elapsed, gpu_count):
    if cpu_count <= 0 or not math.isfinite(elapsed) or elapsed <= 0:
        raise ValueError('CPU workload did not complete')
    value = cpu_count / elapsed
    if gpu_count is not None:
        if gpu_count <= 0:
            raise ValueError('GPU workload did not complete')
        value = math.sqrt(value * gpu_count / elapsed)
    return {'score': value, 'unit': 'builtin-v1'}


def bind(library, name, arguments):
    function = getattr(library, name)
    function.argtypes = arguments
    function.restype = ct.c_int
    return function


def check(function, *arguments):
    result = function(*arguments)
    if result:
        raise RuntimeError(f'{function.__name__} failed with code {result}')


class NvidiaWorkload:
    """Three 16 MiB matrices via CUDA/cuBLAS on device zero, plus library workspace."""
    def __init__(self):
        self.context = ct.c_void_p()
        self.handle = ct.c_void_p()
        self.allocations = []
        try:
            self.cuda = ct.CDLL(ct.util.find_library('cuda') or 'libcuda.so.1')
            self.blas = ct.CDLL(ct.util.find_library('cublas') or 'libcublas.so')
        except OSError as error:
            raise RuntimeError('Built-in GPU test needs the NVIDIA driver and CUDA cuBLAS runtime. '
                               'For AMD or other GPUs use an explicit benchmark command.') from error
        ptr = ct.c_void_p
        device_ptr = ct.c_uint64
        integer = ct.c_int
        size = ct.c_size_t
        self.init = bind(self.cuda, 'cuInit', [ct.c_uint])
        self.device_get = bind(self.cuda, 'cuDeviceGet', [ct.POINTER(integer), integer])
        self.context_create = bind(self.cuda, 'cuCtxCreate_v2', [ct.POINTER(ptr), ct.c_uint, integer])
        self.context_destroy = bind(self.cuda, 'cuCtxDestroy_v2', [ptr])
        self.allocate = bind(self.cuda, 'cuMemAlloc_v2', [ct.POINTER(device_ptr), size])
        self.free = bind(self.cuda, 'cuMemFree_v2', [device_ptr])
        self.upload = bind(self.cuda, 'cuMemcpyHtoD_v2', [device_ptr, ptr, size])
        self.download = bind(self.cuda, 'cuMemcpyDtoH_v2', [ptr, device_ptr, size])
        self.synchronize = bind(self.cuda, 'cuCtxSynchronize', [])
        self.create = bind(self.blas, 'cublasCreate_v2', [ct.POINTER(ptr)])
        self.destroy = bind(self.blas, 'cublasDestroy_v2', [ptr])
        self.math_mode = bind(self.blas, 'cublasSetMathMode', [ptr, integer])
        self.gemm = bind(self.blas, 'cublasSgemm_v2', [
            ptr, integer, integer, integer, integer, integer, ptr,
            device_ptr, integer, device_ptr, integer, ptr, device_ptr, integer])
        try:
            check(self.init, 0)
            device = integer()
            check(self.device_get, ct.byref(device), 0)
            check(self.context_create, ct.byref(self.context), 0, device)
            check(self.create, ct.byref(self.handle))
            check(self.math_mode, self.handle, 2)  # CUBLAS_PEDANTIC_MATH
            self.n = 2048
            self.rows = array('f', ((i % 17 - 8) / 16 for i in range(self.n)))
            self.columns = array('f', ((j % 13 - 6) / 16 for j in range(self.n)))
            a = self.rows * self.n
            b = array('f')
            for value in self.columns:
                b.extend(array('f', [value]) * self.n)
            self.output = array('f', [0.0]) * (self.n * self.n)
            for host in (a, b, self.output):
                pointer = device_ptr()
                check(self.allocate, ct.byref(pointer), len(host) * host.itemsize)
                self.allocations.append(pointer)
                check(self.upload, pointer, host.buffer_info()[0], len(host) * host.itemsize)
            self.alpha, self.beta = ct.c_float(1.0), ct.c_float(0.0)
        except BaseException:
            self.close()
            raise

    def step(self):
        a, b, c = self.allocations
        # A short queue bounds cancellation latency and avoids unbounded GPU work.
        for _ in range(4):
            check(self.gemm, self.handle, 0, 0, self.n, self.n, self.n,
                  ct.byref(self.alpha), a, self.n, b, self.n,
                  ct.byref(self.beta), c, self.n)
        check(self.synchronize)
        return 4

    def verify(self):
        check(self.download, self.output.buffer_info()[0], self.allocations[2],
              len(self.output) * self.output.itemsize)
        verify_matrix(self.output, self.rows, self.columns)

    def close(self):
        # Destroy resources independently even if an earlier cleanup fails.
        errors = []
        actions = []
        if self.handle.value:
            actions.append((self.destroy, self.handle))
        actions.extend((self.free, pointer) for pointer in self.allocations)
        if self.context.value:
            actions.append((self.context_destroy, self.context))
        for function, argument in actions:
            try:
                check(function, argument)
            except RuntimeError as error:
                errors.append(str(error))
        self.handle = ct.c_void_p()
        self.context = ct.c_void_p()
        self.allocations = []
        if errors:
            raise RuntimeError('; '.join(errors))


def run(seconds, use_gpu):
    if os.getuid() == 0 or os.geteuid() == 0:
        raise RuntimeError('Built-in benchmark must never run as root')
    gpu = NvidiaWorkload() if use_gpu else None
    stop = threading.Event()
    counts = [0]
    errors = []

    def cpu_work():
        payload = bytes(1024 * 1024)
        expected = bytes.fromhex('30e14955ebf1352266dc2ff8067e68104607e750abb9d3b36582b8af909fcb58')
        try:
            while not stop.is_set():
                if hashlib.sha256(payload).digest() != expected:
                    raise ValueError('CPU result is incorrect; refusing a performance score')
                counts[0] += 1
        except BaseException as error:
            errors.append(error)
            stop.set()

    worker = threading.Thread(target=cpu_work, daemon=True)
    gpu_count = 0 if gpu else None
    try:
        if gpu:
            gpu.step()  # Exclude lazy cuBLAS initialization from the measured interval.
            gpu.verify()
        started = time.monotonic()
        worker.start()
        while time.monotonic() - started < seconds and not stop.is_set():
            if gpu:
                gpu_count += gpu.step()
            else:
                stop.wait(0.05)
        stop.set()
        worker.join()
        elapsed = time.monotonic() - started
        if errors:
            raise errors[0]
        if gpu:
            gpu.verify()
        return score(counts[0], elapsed, gpu_count)
    finally:
        stop.set()
        if worker.ident is not None:
            worker.join()
        if gpu:
            gpu.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seconds', type=int, choices=range(10, 241), default=20)
    parser.add_argument('--gpu', action='store_true')
    args = parser.parse_args()
    try:
        result = run(args.seconds, args.gpu)
    except Exception as error:
        print(f'Built-in benchmark: {error}', file=sys.stderr)
        return 1
    print(json.dumps(result, allow_nan=False))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
