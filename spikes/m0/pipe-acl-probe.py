"""No compilation or Codex: measure Windows named-pipe security API behavior."""
import ctypes as c
from ctypes import wintypes as w
import uuid

kernel = c.WinDLL("kernel32", use_last_error=True)
security = c.WinDLL("advapi32", use_last_error=True)
kernel.CreateNamedPipeW.argtypes = [w.LPCWSTR,w.DWORD,w.DWORD,w.DWORD,w.DWORD,w.DWORD,w.DWORD,c.c_void_p]
kernel.CreateNamedPipeW.restype = w.HANDLE
kernel.CloseHandle.argtypes = [w.HANDLE]
kernel.LocalFree.argtypes = [c.c_void_p]
security.GetSecurityInfo.argtypes = [w.HANDLE,c.c_int,w.DWORD,c.c_void_p,c.c_void_p,c.c_void_p,c.c_void_p,c.POINTER(c.c_void_p)]
security.GetSecurityInfo.restype = w.DWORD
security.SetSecurityInfo.argtypes = [w.HANDLE,c.c_int,w.DWORD,c.c_void_p,c.c_void_p,c.c_void_p,c.c_void_p]
security.SetSecurityInfo.restype = w.DWORD
security.ConvertStringSecurityDescriptorToSecurityDescriptorW.argtypes = [w.LPCWSTR,w.DWORD,c.POINTER(c.c_void_p),c.c_void_p]
security.GetSecurityDescriptorDacl.argtypes = [c.c_void_p,c.POINTER(w.BOOL),c.POINTER(c.c_void_p),c.POINTER(w.BOOL)]
handle = kernel.CreateNamedPipeW("\\\\.\\pipe\\wf-acl-probe-" + str(uuid.uuid4()),3|0x40000,0x8,1,4096,4096,0,None)
if handle == c.c_void_p(-1).value:
    raise c.WinError(c.get_last_error())
try:
    for kind in (1,6):
        descriptor=c.c_void_p()
        result=security.GetSecurityInfo(handle,kind,7,None,None,None,None,c.byref(descriptor))
        print("GetSecurityInfo",kind,result,flush=True)
        if descriptor.value:
            kernel.LocalFree(descriptor)
    descriptor=c.c_void_p()
    if not security.ConvertStringSecurityDescriptorToSecurityDescriptorW("D:P(A;;GA;;;OW)",1,c.byref(descriptor),None):
        raise c.WinError(c.get_last_error())
    try:
        present=w.BOOL();defaulted=w.BOOL();acl=c.c_void_p()
        if not security.GetSecurityDescriptorDacl(descriptor,c.byref(present),c.byref(acl),c.byref(defaulted)):
            raise c.WinError(c.get_last_error())
        for kind in (1,6):
            print("SetSecurityInfo",kind,security.SetSecurityInfo(handle,kind,4|0x80000000,None,None,acl,None),flush=True)
    finally:
        kernel.LocalFree(descriptor)
finally:
    kernel.CloseHandle(handle)
