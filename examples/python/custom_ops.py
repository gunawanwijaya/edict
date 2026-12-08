#!/usr/bin/env python3
import ctypes
import json
import pathlib
import platform
import re
import struct

OP_ABI_VERSION = 0
OP_AMEND = 1
OP_CHECK_BATCH = 2
OP_CLEAR = 3
OP_PRUNE_HISTORY = 7
OP_FSA_START = 8
OP_FSA_STEP = 9
OP_PEEK = 10


def load_edict() -> ctypes.CDLL:
    root = pathlib.Path(__file__).resolve().parents[2]
    ext = {"Darwin": "libedict.dylib", "Windows": "edict.dll"}.get(
        platform.system(), "libedict.so"
    )
    lib = ctypes.CDLL(str(root / "target" / "release" / ext))
    lib.alloc.argtypes = [ctypes.c_size_t]
    lib.alloc.restype = ctypes.c_void_p
    lib.dealloc.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    lib.dealloc.restype = None
    lib.edict_call.argtypes = [
        ctypes.c_uint32,
        ctypes.c_void_p,
        ctypes.c_size_t,
        ctypes.POINTER(ctypes.c_size_t),
    ]
    lib.edict_call.restype = ctypes.c_void_p
    return lib


HOST_VALIDATE_CFUNC = ctypes.CFUNCTYPE(
    ctypes.c_int32,
    ctypes.c_void_p,
    ctypes.c_size_t,
    ctypes.c_void_p,
    ctypes.c_size_t,
    ctypes.c_void_p,
    ctypes.c_size_t,
)


def read_slice(ptr: int, length: int) -> str:
    return "" if not ptr or length == 0 else ctypes.string_at(ptr, length).decode("utf-8")


@HOST_VALIDATE_CFUNC
def py_custom_validator(op_p, op_l, arg_p, arg_l, usr_p, usr_l) -> int:
    op = read_slice(op_p, op_l)
    arg = read_slice(arg_p, arg_l)
    usr = read_slice(usr_p, usr_l)

    if op == "py.regex":
        return 0 if re.fullmatch(arg, usr) else 31
    if op == "py.json_keys":
        try:
            doc = json.loads(usr)
            needed = [k for k in arg.split("|") if k]
            return 0 if isinstance(doc, dict) and all(k in doc for k in needed) else 32
        except json.JSONDecodeError:
            return 33
    return 404


def call_op(lib: ctypes.CDLL, op: int, payload: bytes = b"") -> tuple[int, bytes]:
    in_len = len(payload)
    in_ptr = lib.alloc(in_len) if in_len else None
    if in_len:
        ctypes.memmove(in_ptr, payload, in_len)
    out_len = ctypes.c_size_t(0)
    out_ptr = lib.edict_call(op, in_ptr, in_len, ctypes.byref(out_len))
    if in_len:
        lib.dealloc(in_ptr, in_len)
    raw = ctypes.string_at(out_ptr, out_len.value)
    lib.dealloc(out_ptr, out_len.value)
    (code,) = struct.unpack("<i", raw[:4])
    return code, raw[4:]


def main() -> None:
    lib = load_edict()
    lib.edict_set_validator.argtypes = [HOST_VALIDATE_CFUNC]
    lib.edict_set_validator(py_custom_validator)

    _, ver = call_op(lib, OP_ABI_VERSION)
    print("ABI version:", struct.unpack("<I", ver)[0])

    call_op(lib, OP_CLEAR)
    rules_csv = (
        "kind,id,on,op,args,edges,meta\n"
        "G,doc.id,1,py.regex,^DOC-[0-9]{4}$,,\n"
        "G,doc.body,1,py.json_keys,actor|checksum,cites:doc.id,\n"
        "G,doc.size,1,within,10..200,,\n"
        "S,validate_doc,1,ingest.verify,doc.id|doc.body|doc.size,on_pass:archive,start=1\n"
        "S,archive,1,ingest.store,,,\n"
    ).encode("utf-8")
    assert call_op(lib, OP_AMEND, rules_csv)[0] == 0

    # Hot-amend doc.size to 10..500 (creates H snapshot doc.size@1)
    amend_csv = b"kind,id,op,args,decision\nG,doc.size,within,10..500,allow larger payloads\n"
    assert call_op(lib, OP_AMEND, amend_csv)[0] == 0

    batch = b'doc.id,DOC-2048\ndoc.body,"{""actor"":""svc"",""checksum"":""a1""}"\ndoc.size,320\n'
    code, reply = call_op(lib, OP_CHECK_BATCH, batch)
    print("batch check code:", code, "\n" + reply.decode().strip())

    _, start_info = call_op(lib, OP_FSA_START)
    print("FSA started:", start_info.decode())

    # Peek bypassing archive -> immediate acceptance without mutating live FSA
    peek_payload = b"kind,id,on,op\nS,archive,0,ingest.store\n---\n" + batch
    print("peek:", call_op(lib, OP_PEEK, peek_payload)[1].decode())

    print("step 1:", call_op(lib, OP_FSA_STEP, b"mutated=0\n" + batch)[1].decode())
    print("step 2:", call_op(lib, OP_FSA_STEP, b"mutated=0\n")[1].decode())

    _, pruned_raw = call_op(lib, OP_PRUNE_HISTORY)
    print("pruned history rows:", struct.unpack("<I", pruned_raw)[0])


if __name__ == "__main__":
    main()
