use std::collections::HashSet;
use std::io;
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Arc;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    ERROR_MORE_DATA, HANDLE, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL,
    STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING,
};
use windows_sys::Win32::System::JobObjects::{
    IsProcessInJob, JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList,
    QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use super::owned;

#[derive(Clone, Eq, PartialEq)]
pub struct ProcessEvidence {
    pub image: String,
    pub command_line: Option<String>,
}

pub(super) struct JobEvidence {
    members: Vec<(u32, OwnedHandle, ProcessEvidence)>,
    pid_buffer: Vec<usize>,
    untracked: HashSet<u32>,
    evidence: Arc<[ProcessEvidence]>,
}

impl JobEvidence {
    pub(super) fn new() -> Self {
        Self {
            members: Vec::new(),
            pid_buffer: vec![0; HEADER_WORDS + 16],
            untracked: HashSet::new(),
            evidence: Arc::default(),
        }
    }

    pub(super) fn snapshot(
        &mut self,
        job: HANDLE,
        root_pid: u32,
    ) -> io::Result<(bool, &Arc<[ProcessEvidence]>)> {
        let pids = job_pids(job, &mut self.pid_buffer)?;
        self.untracked.clear();
        self.untracked.extend(
            pids.iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .filter(|&pid| pid != root_pid && pid != 0),
        );
        let has_descendants = !self.untracked.is_empty();
        let previous_count = self.members.len();
        self.members
            .retain(|(pid, _, _)| self.untracked.remove(pid));
        let mut changed = self.members.len() != previous_count;
        for &pid in pids {
            let Ok(pid) = u32::try_from(pid) else {
                continue;
            };
            if self.untracked.remove(&pid)
                && let Some((handle, evidence)) = process_evidence(job, pid)
            {
                // Keep the process object alive for as long as its evidence is cached. This
                // keeps the PID from being reused for another process between snapshots.
                self.members.push((pid, handle, evidence));
                changed = true;
            }
        }
        if changed {
            self.evidence = self
                .members
                .iter()
                .map(|(_, _, member)| member.clone())
                .collect();
        }
        Ok((has_descendants, &self.evidence))
    }
}

const HEADER_WORDS: usize =
    offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();

fn job_pids(job: HANDLE, buffer: &mut Vec<usize>) -> io::Result<&[usize]> {
    const MAX_PROCESSES: usize = 16_384;
    for _ in 0..3 {
        // SAFETY: The buffer is suitably aligned and holds the fixed header followed by
        // space for the variable-sized PID array. The caller owns the queried job.
        let result = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
                null_mut(),
            )
        };
        let error = (result == 0).then(io::Error::last_os_error);
        if let Some(error) = error
            && error.raw_os_error() != Some(ERROR_MORE_DATA as i32)
        {
            return Err(error);
        }
        // SAFETY: The first two DWORDs are initialized output from QueryInformationJobObject.
        let header = buffer.as_ptr().cast::<u32>();
        let (assigned, returned) =
            unsafe { (header.read() as usize, header.add(1).read() as usize) };
        if result != 0 && returned == assigned && returned <= buffer.len() - HEADER_WORDS {
            return Ok(&buffer[HEADER_WORDS..HEADER_WORDS + returned]);
        }
        let capacity = (buffer.len() - HEADER_WORDS)
            .saturating_mul(2)
            .max(assigned);
        if capacity > MAX_PROCESSES {
            break;
        }
        buffer.resize(HEADER_WORDS + capacity, 0);
    }
    Err(io::Error::other(
        "could not obtain the terminal job's process list",
    ))
}

fn process_evidence(job: HANDLE, pid: u32) -> Option<(OwnedHandle, ProcessEvidence)> {
    // SAFETY: This requests query-only access for the PID reported by our own job.
    let process = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }).ok()?;
    let raw = process.as_raw_handle();
    let mut member = 0;
    // SAFETY: Both handles are live and the output argument is writable. Confirm that the PID
    // was not reused by a process outside this job between listing and opening it.
    if unsafe { IsProcessInJob(raw, job, &mut member) } == 0 || member == 0 {
        return None;
    }

    let image = process_image(raw)?;
    // Only interpreter/wrapper command lines are needed to identify script-based CLIs.
    // Executable-backed CLIs are recognized by their image paths.
    let command_line = is_interpreter(&image).then(|| command_line(raw)).flatten();
    Some((
        process,
        ProcessEvidence {
            image,
            command_line,
        },
    ))
}

fn process_image(process: HANDLE) -> Option<String> {
    let mut image = vec![0; 32768];
    let mut units = image.len() as u32;
    // SAFETY: The process handle is live, and the buffer has the advertised capacity.
    if unsafe { QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut units) } == 0 {
        return None;
    }
    let image = image.get(..units as usize)?;
    Some(String::from_utf16_lossy(image))
}

fn is_interpreter(image: &str) -> bool {
    let name = Path::new(image).file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| {
        ["node.exe", "bun.exe"]
            .iter()
            .any(|interpreter| name.eq_ignore_ascii_case(interpreter))
    })
}

fn command_line(process: HANDLE) -> Option<String> {
    let mut required = 0;
    // SAFETY: A null buffer with length zero only requests the size.
    let result = unsafe {
        NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            null_mut(),
            0,
            &mut required,
        )
    };
    if !needs_buffer(result) {
        return None;
    }
    for _ in 0..2 {
        let bytes = required as usize;
        if !(size_of::<UNICODE_STRING>()..=size_of::<UNICODE_STRING>() + usize::from(u16::MAX))
            .contains(&bytes)
        {
            return None;
        }
        let mut buffer = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: The aligned writable buffer is at least `required` bytes.
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                ProcessCommandLineInformation,
                buffer.as_mut_ptr().cast(),
                required,
                &mut required,
            )
        };
        if needs_buffer(status) {
            continue;
        }
        if status < 0 {
            return None;
        }
        // SAFETY: A successful query wrote a header at the start of this aligned buffer.
        let header = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
        let len = usize::from(header.Length);
        let offset = header.Buffer.addr().checked_sub(buffer.as_ptr().addr())?;
        if !len.is_multiple_of(2)
            || len == 0
            || offset < size_of::<UNICODE_STRING>()
            || offset.checked_add(len)? > bytes
        {
            return None;
        }
        // SAFETY: The full slice lies in the initialized buffer. Decode bytes to avoid relying
        // on an untrusted pointer returned in the header.
        let data = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes) };
        let units: Vec<_> = data[offset..offset + len]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_ne_bytes)
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    None
}

fn needs_buffer(status: i32) -> bool {
    matches!(
        status,
        STATUS_BUFFER_TOO_SMALL | STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_OVERFLOW
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_native_process_command_line() {
        // SAFETY: GetCurrentProcess provides a borrowed pseudo-handle to this test process.
        let current = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
        let command = super::command_line(current).expect("current process command line");
        let executable = std::env::current_exe().unwrap();
        assert!(command.contains(executable.file_name().unwrap().to_str().unwrap()));
    }
}
