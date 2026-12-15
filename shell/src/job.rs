//! A Windows job around the programs of one terminal: the shell and everything it starts.
//! The job is how their cost is counted exactly, and closing it ends them all, so that nothing
//! a terminal started outlives it.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    PROCESS_VM_READ,
};

pub struct Job(HANDLE);

/// The ids of the processes in a job, as Windows hands them over.
#[repr(C)]
struct Ids {
    assigned: u32,
    listed: u32,
    ids: [usize; 1024],
}

/// What a set of programs has cost so far.
#[derive(Debug, Clone, Copy, Default)]
pub struct Count {
    /// Processor time since they started, in units of 100 nanoseconds.
    pub busy: u64,
    pub memory: u64,
    pub processes: u32,
}

fn memory(process: HANDLE) -> u64 {
    // SAFETY: the counters are a plain structure of the size given, written by the call.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        match K32GetProcessMemoryInfo(process, &mut counters, size) {
            0 => 0,
            _ => counters.WorkingSetSize as u64,
        }
    }
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

impl Job {
    /// A job with the process `pid` in it. Whatever that process starts from now on is in it too.
    pub fn around(pid: u32) -> Option<Job> {
        // SAFETY: every handle is checked before use and closed once; the structure given to the
        // job is of the type and size its class asks for.
        unsafe {
            let job = CreateJobObjectW(null_mut(), null_mut());
            if job.is_null() {
                return None;
            }
            let job = Job(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), size);
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return None;
            }
            let assigned = AssignProcessToJobObject(job.0, process);
            CloseHandle(process);
            (assigned != 0).then_some(job)
        }
    }

    /// Puts every program in the job behind everything else on the machine, or back as usual.
    pub fn behind(&self, behind: bool) {
        // SAFETY: the structure given to the job is of the type and size its class asks for.
        unsafe {
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PRIORITY_CLASS;
            limits.BasicLimitInformation.PriorityClass = if behind { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            SetInformationJobObject(self.0, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), size);
        }
    }

    fn working_set(&self) -> u64 {
        // SAFETY: the list is a plain structure of the size given; only the ids Windows says it
        // wrote are read, and each process handle is checked and closed.
        unsafe {
            let mut list: Ids = zeroed();
            let size = size_of::<Ids>() as u32;
            if QueryInformationJobObject(self.0, JobObjectBasicProcessIdList, (&raw mut list).cast::<c_void>(), size, null_mut()) == 0 {
                return 0;
            }
            let listed = (list.listed as usize).min(list.ids.len());
            list.ids[..listed].iter().fold(0, |sum, &id| {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id as u32);
                if process.is_null() {
                    return sum;
                }
                let used = memory(process);
                CloseHandle(process);
                sum + used
            })
        }
    }

    /// What the programs in the job have cost so far.
    pub fn count(&self) -> Count {
        // SAFETY: the structure is of the type and size the class asks for.
        let counted = unsafe {
            let mut counted: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
            let size = size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32;
            QueryInformationJobObject(self.0, JobObjectBasicAccountingInformation, (&raw mut counted).cast::<c_void>(), size, null_mut());
            counted
        };
        let busy = (counted.TotalUserTime + counted.TotalKernelTime).max(0) as u64;
        Count { busy, memory: self.working_set(), processes: counted.ActiveProcesses }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is the job's own and is closed once. Closing it ends its processes.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, class: u32, into: *mut c_void, size: u32, written: *mut u32) -> i32;
}

/// Reads `T` from the memory of another process.
unsafe fn peek<T: Copy>(process: HANDLE, address: usize) -> Option<T> {
    let mut value: T = zeroed();
    let read = ReadProcessMemory(process, address as *const c_void, (&raw mut value).cast::<c_void>(), size_of::<T>(), null_mut());
    (read != 0).then_some(value)
}

/// The folder the process `pid` is in now. Windows keeps it in the process's own memory: this
/// reads it from there, at the places a 64-bit process has it.
#[cfg(target_pointer_width = "64")]
pub fn folder(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked and closed; every read from the other process is checked,
    // and the length of the path is bounded before a buffer of that size is filled.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if process.is_null() {
            return None;
        }
        let path = (|| {
            let mut basic = [0usize; 6];
            if NtQueryInformationProcess(process, 0, basic.as_mut_ptr().cast::<c_void>(), size_of::<[usize; 6]>() as u32, null_mut()) != 0 {
                return None;
            }
            let parameters: usize = peek(process, basic[1] + 0x20)?;
            let length: u16 = peek(process, parameters + 0x38)?;
            let buffer: usize = peek(process, parameters + 0x40)?;
            let mut units = vec![0u16; usize::from(length / 2).min(1024)];
            let read = ReadProcessMemory(process, buffer as *const c_void, units.as_mut_ptr().cast::<c_void>(), units.len() * 2, null_mut());
            (read != 0).then(|| String::from_utf16_lossy(&units))
        })();
        CloseHandle(process);
        path
    }
}

/// What this program itself has cost so far.
pub fn own() -> Count {
    // SAFETY: the pseudo-handle of this process needs no closing; the times are plain structures.
    unsafe {
        let process = GetCurrentProcess();
        let mut times: [FILETIME; 4] = zeroed();
        let [created, exited, kernel, user] = &mut times;
        GetProcessTimes(process, created, exited, kernel, user);
        Count { busy: ticks(times[2]) + ticks(times[3]), memory: memory(process), processes: 1 }
    }
}
