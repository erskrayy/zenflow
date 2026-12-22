"""Embedded helper: load the system driver in the system Python process."""
import ctypes as ct
import sys


def checked(fn, *args):
    code = fn(*args)
    if code:
        raise RuntimeError(f'{fn.__name__}: NVML error {code}')


class Device:
    def __init__(self, lib):
        self.lib = lib
        self.handle = ct.c_void_p()
        lib.nvmlDeviceGetHandleByIndex_v2.argtypes = [ct.c_uint, ct.POINTER(ct.c_void_p)]
        lib.nvmlDeviceGetGpcClkVfOffset.argtypes = [ct.c_void_p, ct.POINTER(ct.c_int)]
        lib.nvmlDeviceSetGpcClkVfOffset.argtypes = [ct.c_void_p, ct.c_int]
        checked(lib.nvmlDeviceGetHandleByIndex_v2, 0, ct.byref(self.handle))

    def get(self):
        value = ct.c_int()
        checked(self.lib.nvmlDeviceGetGpcClkVfOffset, self.handle, ct.byref(value))
        return value.value

    def set(self, offset):
        checked(self.lib.nvmlDeviceSetGpcClkVfOffset, self.handle, offset)


def operate(device, offset):
    if offset is None:
        return device.get()
    if not 0 <= offset <= 30:
        raise ValueError('Offset outside 0..30 MHz')
    device.set(offset)
    try:
        actual = device.get()
        if actual != offset:
            raise RuntimeError(f'Offset readback mismatch: {actual} MHz')
        return actual
    except Exception:
        device.set(0)
        raise


if __name__ == '__main__':
    try:
        driver = ct.CDLL(sys.argv[1])
        checked(driver.nvmlInit_v2)
        try:
            print(operate(Device(driver), int(sys.argv[2]) if len(sys.argv) > 2 else None))
        finally:
            driver.nvmlShutdown()
    except (OSError, AttributeError, ValueError, RuntimeError) as error:
        sys.exit(str(error))
