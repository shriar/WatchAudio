use std::ffi::c_void;

extern "C" {
    fn msbc_new() -> *mut c_void;
    fn msbc_free(p: *mut c_void);
    fn msbc_encode(
        p: *mut c_void,
        input: *const c_void,
        inlen: libc::c_ulong,
        out: *mut c_void,
        outcap: libc::c_ulong,
    ) -> libc::c_long;
    fn msbc_decode(
        p: *mut c_void,
        input: *const c_void,
        inlen: libc::c_ulong,
        out: *mut c_void,
        outcap: libc::c_ulong,
    ) -> libc::c_long;
}

pub struct Msbc {
    ptr: *mut c_void,
}

impl Msbc {
    pub fn new() -> Option<Self> {
        let ptr = unsafe { msbc_new() };
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr })
        }
    }

    pub fn encode(&mut self, input: &[u8], out: &mut [u8]) -> Option<usize> {
        let n = unsafe {
            msbc_encode(
                self.ptr,
                input.as_ptr() as *const c_void,
                input.len() as libc::c_ulong,
                out.as_mut_ptr() as *mut c_void,
                out.len() as libc::c_ulong,
            )
        };
        if n > 0 {
            Some(n as usize)
        } else {
            None
        }
    }

    pub fn decode(&mut self, input: &[u8], out: &mut [u8]) -> Option<usize> {
        let n = unsafe {
            msbc_decode(
                self.ptr,
                input.as_ptr() as *const c_void,
                input.len() as libc::c_ulong,
                out.as_mut_ptr() as *mut c_void,
                out.len() as libc::c_ulong,
            )
        };
        if n > 0 {
            Some(n as usize)
        } else {
            None
        }
    }
}

impl Drop for Msbc {
    fn drop(&mut self) {
        unsafe { msbc_free(self.ptr) };
    }
}
