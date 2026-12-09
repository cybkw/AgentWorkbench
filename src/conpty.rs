use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CloseThreadpoolWait, CreateProcessW, CreateThreadpoolWait,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetProcessId, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    PTP_CALLBACK_INSTANCE, PTP_WAIT, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetThreadpoolWait,
    UpdateProcThreadAttribute, WaitForSingleObject, WaitForThreadpoolWaitCallbacks,
};

#[path = "proc_evidence.rs"]
mod proc_evidence;
use proc_evidence::JobEvidence;
pub use proc_evidence::ProcessEvidence;

pub enum TerminalEvent {
    Output(Vec<u8>),
    Processes(Arc<[ProcessEvidence]>),
    Exited,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum CodexHome {
    Inherit,
    Default,
    Custom(PathBuf),
}

pub struct TerminalSession {
    input: InputQueue,
    events: Receiver<TerminalEvent>,
    control: Arc<Control>,
    waker: Arc<Mutex<Option<Wake>>>,
    codex_home: CodexHome,
}

const MAX_INPUT_BYTES: usize = 1024 * 1024;
const INPUT_QUEUE_BYTES: usize = 2 * MAX_INPUT_BYTES;

struct InputQueue {
    sender: SyncSender<QueuedInput>,
    bytes: Arc<AtomicUsize>,
}

impl InputQueue {
    fn new() -> (Self, Receiver<QueuedInput>) {
        let (sender, receiver) = mpsc::sync_channel(64);
        (
            Self {
                sender,
                bytes: Arc::new(AtomicUsize::new(0)),
            },
            receiver,
        )
    }

    fn try_send(&self, bytes: Vec<u8>) -> io::Result<()> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "terminal input exceeds 1 MiB",
            ));
        }
        let len = bytes.len();
        self.bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |pending| {
                (pending + len <= INPUT_QUEUE_BYTES).then_some(pending + len)
            })
            .map_err(|_| input_queue_full())?;
        self.sender
            .try_send(QueuedInput {
                bytes: bytes.into_boxed_slice(),
                pending: Arc::clone(&self.bytes),
            })
            .map_err(|error| match error {
                TrySendError::Full(_) => input_queue_full(),
                TrySendError::Disconnected(_) => closed_terminal(),
            })
    }
}

struct QueuedInput {
    bytes: Box<[u8]>,
    pending: Arc<AtomicUsize>,
}

impl Drop for QueuedInput {
    fn drop(&mut self) {
        self.pending.fetch_sub(self.bytes.len(), Ordering::Relaxed);
    }
}

fn input_queue_full() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "terminal input queue is full")
}

impl TerminalSession {
    #[cfg(test)]
    pub fn from_test_events(events: Receiver<TerminalEvent>) -> Self {
        // SAFETY: INVALID_HANDLE_VALUE creates a standalone port for the drop signal.
        let port = owned(unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) })
            .unwrap();
        Self {
            input: InputQueue::new().0,
            events,
            control: Arc::new(Control {
                port,
                dimensions: AtomicU32::new(pack_size(80, 24)),
                watch_processes: AtomicBool::new(false),
            }),
            waker: Arc::new(Mutex::new(None)),
            codex_home: CodexHome::Inherit,
        }
    }

    pub fn spawn(
        program: &Path,
        args: &[OsString],
        cwd: &Path,
        cols: u16,
        rows: u16,
        codex_home: &CodexHome,
    ) -> io::Result<Self> {
        let size = geometry(cols, rows)?;
        let command = ChildCommand::new(program, args, cwd, codex_home)?;
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        // SAFETY: INVALID_HANDLE_VALUE creates a new standalone completion port.
        let port =
            owned(unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) })?;
        let control = Arc::new(Control {
            port,
            dimensions: AtomicU32::new(pack_size(cols, rows)),
            watch_processes: AtomicBool::new(false),
        });
        let (input, input_rx) = InputQueue::new();
        let (output_tx, events) = mpsc::sync_channel(128);
        let waker = Arc::new(Mutex::new(None));

        let reader_waker = Arc::clone(&waker);
        let reader_output = output_tx.clone();
        thread::Builder::new()
            .name("workbench-pty-output".into())
            .spawn(move || read_output(File::from(output_read), reader_output, &reader_waker))?;
        thread::Builder::new()
            .name("workbench-pty-input".into())
            .spawn(move || {
                let mut pipe = File::from(input_write);
                while let Ok(input) = input_rx.recv() {
                    if pipe.write_all(&input.bytes).is_err() {
                        break;
                    }
                }
            })?;

        let (start_tx, start_rx) = mpsc::sync_channel(1);
        let child_control = Arc::clone(&control);
        let child_waker = Arc::clone(&waker);
        thread::Builder::new()
            .name("workbench-pty-process".into())
            .spawn(move || {
                let console = match Pseudoconsole::new(size, &input_read, &output_write) {
                    Ok(console) => console,
                    Err(error) => {
                        let _ = start_tx.send(Err(error));
                        return;
                    }
                };
                let child = command.spawn(&console, &child_control.port);
                drop((input_read, output_write));
                match child {
                    Ok((job, process)) => {
                        if start_tx.send(Ok(())).is_ok() {
                            child_control.wait_for_exit(
                                &console,
                                size,
                                &process,
                                &job,
                                &output_tx,
                                &child_waker,
                            );
                        }
                        // Close the job first to end the entire terminal's process tree.
                        drop(job);
                    }
                    Err(error) => {
                        let _ = start_tx.send(Err(error));
                    }
                }
                // The output thread drains ConPTY's last frame while older Windows consoles
                // perform synchronous shutdown.
                drop(console);
            })?;
        start_rx
            .recv()
            .map_err(|_| io::Error::other("ConPTY startup worker exited"))??;
        Ok(Self {
            input,
            events,
            control,
            waker,
            codex_home: match codex_home {
                CodexHome::Inherit => std::env::var_os("CODEX_HOME")
                    .filter(|home| !home.is_empty())
                    .map_or(CodexHome::Default, |home| CodexHome::Custom(cwd.join(home))),
                home => home.clone(),
            },
        })
    }

    pub fn codex_home(&self) -> &CodexHome {
        &self.codex_home
    }

    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let wake: Wake = Arc::new(wake);
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&wake));
        // Output may already be queued since this callback is set after startup.
        wake();
    }

    /// Watch descendants of the interactive shell. The shell itself is excluded.
    pub fn watch_processes(&self) {
        if !self.control.watch_processes.swap(true, Ordering::AcqRel) {
            let _ = self.control.signal();
        }
    }

    /// Queue input for the dedicated pipe writer without blocking the UI.
    pub fn write(&self, bytes: Vec<u8>) -> io::Result<()> {
        if self.control.dimensions.load(Ordering::Acquire) == 0 {
            return Err(closed_terminal());
        }
        let submitted = matches!(bytes.last(), Some(b'\r' | b'\n'));
        self.input.try_send(bytes)?;
        if submitted && self.control.watch_processes.load(Ordering::Acquire) {
            let _ = self.control.post(COMMAND_PACKET);
        }
        Ok(())
    }

    /// Request new terminal dimensions. Rapid requests coalesce on the ConPTY worker.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        geometry(cols, rows)?;
        let next = pack_size(cols, rows);
        let previous = self
            .control
            .dimensions
            .try_update(Ordering::AcqRel, Ordering::Acquire, |previous| {
                (previous != 0).then_some(next)
            })
            .map_err(|_| closed_terminal())?;
        if previous == next {
            return Ok(());
        }
        self.control.signal()
    }

    /// Drain output for every running session to keep the ConPTY pipes flowing.
    pub fn try_recv(&self) -> Result<TerminalEvent, TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.control.dimensions.store(0, Ordering::Release);
        let _ = self.control.signal();
    }
}

fn read_output(mut pipe: File, events: SyncSender<TerminalEvent>, waker: &Mutex<Option<Wake>>) {
    let mut buffer = [0; 8192];
    let mut receiver_alive = true;
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                // Keep draining when the UI drops the session so closing the console can finish.
                if receiver_alive {
                    receiver_alive = events
                        .send(TerminalEvent::Output(buffer[..n].to_vec()))
                        .is_ok();
                    if receiver_alive {
                        notify(waker);
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if receiver_alive && events.send(TerminalEvent::Exited).is_ok() {
        notify(waker);
    }
}

fn notify(waker: &Mutex<Option<Wake>>) {
    let callback = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(callback) = callback {
        callback();
    }
}

struct Control {
    port: OwnedHandle,
    // Two nonzero u16 dimensions in one word. Zero requests or indicates shutdown.
    dimensions: AtomicU32,
    watch_processes: AtomicBool,
}

const CONTROL_PACKET: usize = 1;
const JOB_PACKET: usize = 2;
const PROCESS_EXIT_PACKET: usize = 3;
const COMMAND_PACKET: usize = 4;

impl Control {
    fn signal(&self) -> io::Result<()> {
        self.post(CONTROL_PACKET)
    }

    fn post(&self, key: usize) -> io::Result<()> {
        // SAFETY: The port is alive and the posted packet contains no pointer to dereference.
        check(unsafe { PostQueuedCompletionStatus(self.port.as_raw_handle(), 0, key, null()) })
    }

    fn wait_for_exit(
        &self,
        console: &Pseudoconsole,
        initial_size: COORD,
        process: &OwnedHandle,
        job: &OwnedHandle,
        events: &SyncSender<TerminalEvent>,
        waker: &Mutex<Option<Wake>>,
    ) {
        let process = process.as_raw_handle();
        let port = self.port.as_raw_handle();
        let exit_wait = ProcessExitWait::new(port, process);
        // SAFETY: The worker still owns the process handle.
        let root_pid = unsafe { GetProcessId(process) };
        let mut watch = None;
        let mut applied = pack_size(initial_size.X as u16, initial_size.Y as u16);
        let exit_timeout = if exit_wait.is_some() { INFINITE } else { 1000 };
        loop {
            let evidence_timeout = watch.as_ref().map_or(INFINITE, EvidenceWatch::timeout);
            let Ok(packet) = next_packet(port, exit_timeout.min(evidence_timeout)) else {
                break;
            };
            // SAFETY: If registration failed, a zero-duration wait probes our own live handle.
            if packet == Some(PROCESS_EXIT_PACKET)
                || (exit_wait.is_none()
                    && unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0)
            {
                break;
            }
            let dimensions = self.dimensions.load(Ordering::Acquire);
            if dimensions == 0 {
                break;
            }
            if dimensions != applied {
                let size = COORD {
                    X: (dimensions >> 16) as i16,
                    Y: dimensions as i16,
                };
                // SAFETY: This worker owns the live pseudoconsole and serializes its operations.
                unsafe { ResizePseudoConsole(console.0, size) };
                applied = dimensions;
            }
            if watch.is_none() && self.watch_processes.load(Ordering::Acquire) {
                watch = Some(EvidenceWatch::new());
            }
            if let Some(watch) = &mut watch {
                if packet == Some(JOB_PACKET) {
                    watch.job_changed();
                }
                if packet == Some(COMMAND_PACKET) {
                    watch.command_submitted();
                }
                watch.refresh_if_due(job.as_raw_handle(), root_pid, events, waker);
            }
        }
        self.dimensions.store(0, Ordering::Release);
    }
}

fn next_packet(port: HANDLE, timeout: u32) -> io::Result<Option<usize>> {
    let mut message = 0;
    let mut key = 0;
    let mut payload = null_mut();
    // SAFETY: The port is live and each out parameter is writable. We only use the opaque key.
    if unsafe { GetQueuedCompletionStatus(port, &mut message, &mut key, &mut payload, timeout) }
        != 0
    {
        return Ok(Some(key));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(WAIT_TIMEOUT as i32) {
        Ok(None)
    } else {
        Err(error)
    }
}

struct ProcessExitWait(PTP_WAIT);

impl ProcessExitWait {
    fn new(port: HANDLE, process: HANDLE) -> Option<Self> {
        // SAFETY: The worker keeps both handles live until this registration is dropped.
        let wait = unsafe { CreateThreadpoolWait(Some(post_exit), port, null()) };
        if wait == 0 {
            return None;
        }
        // SAFETY: The new registration watches the live process without a timeout.
        unsafe { SetThreadpoolWait(wait, process, null()) };
        Some(Self(wait))
    }
}

impl Drop for ProcessExitWait {
    fn drop(&mut self) {
        // SAFETY: Unregister the wait and finish any running callback before closing the port
        // and process handles that the registration borrows.
        unsafe {
            SetThreadpoolWait(self.0, null_mut(), null());
            WaitForThreadpoolWaitCallbacks(self.0, 1);
            CloseThreadpoolWait(self.0);
        }
    }
}

unsafe extern "system" fn post_exit(
    _: PTP_CALLBACK_INSTANCE,
    port: *mut c_void,
    _: PTP_WAIT,
    _: u32,
) {
    // SAFETY: The wait registration guarantees the completion port is alive during the callback.
    unsafe { PostQueuedCompletionStatus(port, 0, PROCESS_EXIT_PACKET, null()) };
}

struct EvidenceWatch {
    job: JobEvidence,
    published: Arc<[ProcessEvidence]>,
    next_check: Option<Instant>,
    command_grace: Option<Instant>,
}

impl EvidenceWatch {
    fn new() -> Self {
        Self {
            job: JobEvidence::new(),
            published: Arc::default(),
            next_check: Some(Instant::now()),
            command_grace: None,
        }
    }

    fn job_changed(&mut self) {
        // A short coalescing window avoids querying after each intermediate process in a
        // command/script launcher chain.
        let due = Instant::now() + Duration::from_millis(40);
        self.next_check = Some(self.next_check.map_or(due, |previous| previous.min(due)));
    }

    fn command_submitted(&mut self) {
        // Job notifications are best effort. Retry briefly after a submitted line,
        // even when the snapshot was previously idle.
        self.command_grace = Some(Instant::now() + Duration::from_secs(4));
        self.job_changed();
    }

    fn timeout(&self) -> u32 {
        self.next_check.map_or(INFINITE, |time| {
            let duration = time.saturating_duration_since(Instant::now());
            if duration.is_zero() {
                0
            } else {
                duration.as_millis() as u32 + 1
            }
        })
    }

    fn refresh_if_due(
        &mut self,
        job: HANDLE,
        root_pid: u32,
        events: &SyncSender<TerminalEvent>,
        waker: &Mutex<Option<Wake>>,
    ) {
        if !self.next_check.is_some_and(|time| time <= Instant::now()) {
            return;
        }
        let now = Instant::now();
        // Job completion messages are best effort. Reconcile occasionally while children
        // exist, but leave an idle shell completely event-driven.
        let retry = now + Duration::from_secs(2);
        let during_start = self
            .command_grace
            .filter(|deadline| *deadline > now)
            .map(|deadline| deadline.min(now + Duration::from_millis(500)));
        let Ok((has_children, evidence)) = self.job.snapshot(job, root_pid) else {
            self.next_check =
                during_start.or_else(|| (!self.published.is_empty()).then_some(retry));
            return;
        };
        self.next_check = during_start.or_else(|| has_children.then_some(retry));
        if Arc::ptr_eq(evidence, &self.published) {
            return;
        }
        if evidence == &self.published {
            self.published = Arc::clone(evidence);
            return;
        }
        match events.try_send(TerminalEvent::Processes(Arc::clone(evidence))) {
            Ok(()) => {
                self.published = Arc::clone(evidence);
                notify(waker);
            }
            Err(TrySendError::Full(_)) => {
                self.next_check = Some(now + Duration::from_millis(150));
            }
            Err(TrySendError::Disconnected(_)) => self.next_check = None,
        }
    }
}

struct Pseudoconsole(HPCON);

impl Pseudoconsole {
    fn new(size: COORD, input: &OwnedHandle, output: &OwnedHandle) -> io::Result<Self> {
        let mut handle = 0;
        // SAFETY: These are the live synchronous read and write ends expected by ConPTY.
        let result = unsafe {
            CreatePseudoConsole(
                size,
                input.as_raw_handle(),
                output.as_raw_handle(),
                0,
                &mut handle,
            )
        };
        if result < 0 {
            if result as u32 & 0xffff_0000 == 0x8007_0000 {
                return Err(io::Error::from_raw_os_error(result & 0xffff));
            }
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed with HRESULT 0x{:08x}",
                result as u32
            )));
        }
        Ok(Self(handle))
    }
}

impl Drop for Pseudoconsole {
    fn drop(&mut self) {
        // SAFETY: This is the unique owner of the HPCON handle.
        unsafe { ClosePseudoConsole(self.0) };
    }
}

struct ChildCommand {
    program: Vec<u16>,
    command_line: Vec<u16>,
    cwd: Vec<u16>,
    environment: Vec<u16>,
}

impl ChildCommand {
    fn new(
        program: &Path,
        args: &[OsString],
        cwd: &Path,
        codex_home: &CodexHome,
    ) -> io::Result<Self> {
        let mut command_line = Vec::new();
        push_arg(&mut command_line, program.as_os_str())?;
        for arg in args {
            command_line.push(b' ' as u16);
            push_arg(&mut command_line, arg)?;
        }
        command_line.push(0);
        Ok(Self {
            program: nul_terminated(program.as_os_str())?,
            command_line,
            cwd: nul_terminated(cwd.as_os_str())?,
            environment: child_environment(codex_home),
        })
    }

    fn spawn(
        mut self,
        console: &Pseudoconsole,
        port: &OwnedHandle,
    ) -> io::Result<(OwnedHandle, OwnedHandle)> {
        let job = create_job(port)?;
        let job_handles = [job.as_raw_handle()];
        let mut attributes = ProcessAttributes::new()?;
        // ConPTY expects the HPCON value itself. The job attribute expects an array of handles.
        // SAFETY: The console and job array remain alive until the attribute list is destroyed.
        unsafe {
            attributes.set(
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                console.0 as *const c_void,
                size_of::<HPCON>(),
            )?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                job_handles.as_ptr().cast(),
                size_of::<HANDLE>(),
            )?;
        }
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Explicitly null standard handles let ConPTY provide them even when the host was
        // started with stdin or stdout redirected.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = attributes.as_ptr();
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: The supplied strings are nul-terminated; the command line and process info are
        // writable, and the initialized startup attributes and environment outlive CreateProcessW.
        check(unsafe {
            CreateProcessW(
                self.program.as_ptr(),
                self.command_line.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                self.environment.as_ptr().cast(),
                self.cwd.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        })?;
        drop(owned(process.hThread)?);
        Ok((job, owned(process.hProcess)?))
    }
}

struct ProcessAttributes(Vec<usize>);

impl ProcessAttributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: The null probe asks Windows to write only the required allocation size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: We supplied the aligned, writable buffer requested by the sizing call.
        check(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 2, 0, &mut bytes)
        })?;
        Ok(Self(storage))
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    unsafe fn set(&mut self, key: u32, value: *const c_void, bytes: usize) -> io::Result<()> {
        // SAFETY: The caller keeps the correctly sized attribute value alive until drop.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                key as usize,
                value,
                bytes,
                null_mut(),
                null_mut(),
            )
        })
    }
}

impl Drop for ProcessAttributes {
    fn drop(&mut self) {
        // SAFETY: The backing storage is live and initialization was successful.
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

fn create_job(port: &OwnedHandle) -> io::Result<OwnedHandle> {
    // SAFETY: An unnamed job with default security requires no input pointers.
    let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The limit buffer is live and its size matches the information class.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    let completion = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: JOB_PACKET as *mut c_void,
        CompletionPort: port.as_raw_handle(),
    };
    // SAFETY: The fully initialized association struct remains alive through the call. The
    // terminal worker owns the port for at least as long as this job.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectAssociateCompletionPortInformation,
            (&completion as *const JOBOBJECT_ASSOCIATE_COMPLETION_PORT).cast(),
            size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
        )
    })?;
    Ok(job)
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: The output pointers are writable. Default security creates noninheritable handles
    // that are passed directly to the pseudoconsole API.
    check(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    Ok((owned(read)?, owned(write)?))
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: All callers pass fresh, unique handles returned by Win32.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn geometry(cols: u16, rows: u16) -> io::Result<COORD> {
    if cols == 0 || rows == 0 || cols > i16::MAX as u16 || rows > i16::MAX as u16 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ConPTY dimensions must be within 1..=32767",
        ));
    }
    Ok(COORD {
        X: cols as i16,
        Y: rows as i16,
    })
}

fn pack_size(cols: u16, rows: u16) -> u32 {
    (u32::from(cols) << 16) | u32::from(rows)
}

fn closed_terminal() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "terminal has exited")
}

fn nul_terminated(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows paths and arguments cannot contain NUL",
        ));
    }
    units.push(0);
    Ok(units)
}

fn push_arg(command: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    const SPACE: u16 = b' ' as u16;
    const TAB: u16 = b'\t' as u16;
    let units = nul_terminated(arg)?;
    let arg = &units[..units.len() - 1];
    let quoted = arg.is_empty() || arg.iter().any(|unit| matches!(*unit, SPACE | TAB | QUOTE));
    if !quoted {
        command.extend_from_slice(arg);
        return Ok(());
    }
    command.push(QUOTE);
    let mut slashes = 0;
    for &unit in arg {
        match unit {
            SLASH => slashes += 1,
            _ => {
                // Windows argument parsers treat backslashes as escapes only before a quote.
                let count = if unit == QUOTE {
                    slashes * 2 + 1
                } else {
                    slashes
                };
                command.extend(std::iter::repeat_n(SLASH, count));
                command.push(unit);
                slashes = 0;
            }
        }
    }
    command.extend(std::iter::repeat_n(SLASH, slashes * 2));
    command.push(QUOTE);
    Ok(())
}

fn child_environment(codex_home: &CodexHome) -> Vec<u16> {
    child_environment_from(std::env::vars_os(), codex_home)
}

fn child_environment_from(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    codex_home: &CodexHome,
) -> Vec<u16> {
    let override_codex = !matches!(codex_home, CodexHome::Inherit);
    // An independently hosted CLI must not report existing global hooks to an enclosing Herdr.
    let mut variables: Vec<_> = vars
        .into_iter()
        .filter(|(key, _)| {
            let key = key.to_string_lossy().to_ascii_uppercase();
            !key.starts_with("HERDR_")
                && !matches!(key.as_str(), "TERM" | "COLORTERM")
                && !(override_codex && matches!(key.as_str(), "CODEX_HOME" | "CODEX_SQLITE_HOME"))
        })
        .collect();
    variables.push(("TERM".into(), "xterm-256color".into()));
    variables.push(("COLORTERM".into(), "truecolor".into()));
    if let CodexHome::Custom(home) = codex_home {
        variables.push(("CODEX_HOME".into(), home.as_os_str().to_owned()));
    }
    variables.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut block = Vec::new();
    for (key, value) in variables {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    use super::*;

    fn powershell(script: &str) -> TerminalSession {
        let system_root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let program = system_root.join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let args = ["-NoLogo", "-NoProfile", "-Command", script].map(OsString::from);
        TerminalSession::spawn(
            &program,
            &args,
            &std::env::current_dir().unwrap(),
            80,
            24,
            &CodexHome::Inherit,
        )
        .unwrap()
    }

    fn wait_until(
        session: &TerminalSession,
        output: &mut Vec<u8>,
        finished: impl Fn(&[u8], bool) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let exited = match session.try_recv() {
                Ok(TerminalEvent::Output(chunk)) => {
                    output.extend(chunk);
                    false
                }
                Ok(TerminalEvent::Processes(_)) => false,
                Ok(TerminalEvent::Exited) => true,
                Err(TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(10));
                    false
                }
                Err(TryRecvError::Disconnected) => panic!("output disconnected before exit"),
            };
            if finished(output, exited) {
                return;
            }
            assert!(
                !exited && Instant::now() < deadline,
                "unexpected ConPTY output: {}",
                String::from_utf8_lossy(output)
            );
        }
    }

    fn contains(output: &[u8], text: &str) -> bool {
        output
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    }

    #[test]
    fn input_queue_releases_byte_budget_after_writing_or_rejecting_input() {
        let (queue, receiver) = InputQueue::new();
        queue.try_send(vec![1; MAX_INPUT_BYTES]).unwrap();
        let writing = receiver.recv().unwrap();
        queue.try_send(vec![2; MAX_INPUT_BYTES]).unwrap();
        assert_eq!(
            queue.try_send(vec![3]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            queue
                .try_send(vec![0; MAX_INPUT_BYTES + 1])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        drop(writing);
        queue.try_send(vec![3]).unwrap();
        let second = receiver.recv().unwrap();
        assert_eq!(second.bytes[0], 2);
        assert_eq!(*receiver.recv().unwrap().bytes, [3]);
        drop(second);

        for _ in 0..64 {
            queue.try_send(vec![4]).unwrap();
        }
        assert_eq!(
            queue.try_send(vec![5]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(queue.bytes.load(Ordering::Relaxed), 64);
        drop(receiver);

        assert_eq!(
            queue.try_send(vec![6]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(queue.bytes.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn conpty_streams_input_output_and_resizes() {
        let mut session = powershell(concat!(
            "[Console]::InputEncoding = [Text.Encoding]::UTF8; ",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; ",
            "[Console]::WriteLine('PTY_READY'); ",
            "$answer = [Console]::ReadLine(); ",
            "[Console]::WriteLine('PTY_REPLY:' + $answer); ",
            "for ($i = 0; $i -lt 100 -and [Console]::WindowWidth -ne 96; $i++) ",
            "{ Start-Sleep -Milliseconds 10 }; ",
            "[Console]::WriteLine('PTY_WIDTH:' + [Console]::WindowWidth); ",
            "[Console]::WriteLine('PTY_CWD:' + [Environment]::CurrentDirectory); ",
            "[Console]::WriteLine('PTY_HERDR:' + [string]($null -eq $env:HERDR_ENV)); ",
            "[Console]::WriteLine('PTY_TERM:' + $env:TERM + ':' + $env:COLORTERM)"
        ));
        let mut output = Vec::new();
        let (wake, wakes) = mpsc::channel();
        session.set_waker(move || {
            let _ = wake.send(());
        });
        wakes.recv_timeout(Duration::from_secs(1)).unwrap();
        wait_until(&session, &mut output, |bytes, _| {
            contains(bytes, "PTY_READY")
        });
        session.resize(96, 32).unwrap();
        session.write("你好🦀\r".as_bytes().to_vec()).unwrap();
        wait_until(&session, &mut output, |_, exited| exited);
        let cwd = std::env::current_dir().unwrap();
        assert!(
            contains(&output, "PTY_REPLY:你好🦀"),
            "{}",
            String::from_utf8_lossy(&output)
        );
        assert!(contains(&output, "PTY_WIDTH:96"));
        assert!(contains(&output, &format!("PTY_CWD:{}", cwd.display())));
        assert!(contains(&output, "PTY_HERDR:True"));
        assert!(contains(&output, "PTY_TERM:xterm-256color:truecolor"));
        assert!(wakes.try_recv().is_ok());
    }

    #[test]
    fn conpty_drop_ends_a_live_process() {
        let session =
            powershell("[Console]::WriteLine('PTY_PID:' + $PID + ';'); Start-Sleep -Seconds 30");
        let mut output = Vec::new();
        wait_until(&session, &mut output, |bytes, _| pid(bytes).is_some());
        // SAFETY: Open a synchronization-only handle to the exact PID emitted by the test child.
        let process =
            owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid(&output).unwrap()) }).unwrap();
        drop(session);
        // SAFETY: The process handle is owned and valid for the full bounded wait.
        let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) };
        assert_eq!(wait, WAIT_OBJECT_0);
    }

    #[test]
    fn conpty_reports_interactive_child_start_and_exit_without_ending_shell() {
        let session = powershell(concat!(
            "[Console]::WriteLine('PTY_WATCH_READY'); ",
            "[void][Console]::ReadLine(); ",
            "& (Join-Path $PSHOME 'powershell.exe') -NoLogo -NoProfile -Command ",
            "'Start-Sleep -Milliseconds 900'; ",
            "[void][Console]::ReadLine()"
        ));
        session.watch_processes();
        wait_until(&session, &mut Vec::new(), |bytes, _| {
            contains(bytes, "PTY_WATCH_READY")
        });
        session.write(b"start\r".to_vec()).unwrap();

        wait_for_processes(&session, |members| {
            members.len() == 1
                && Path::new(&members[0].image)
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("powershell.exe"))
                && members[0].command_line.is_none()
        });
        wait_for_processes(&session, |members| members.is_empty());
        session.write(b"end\r".to_vec()).unwrap();
        wait_until(&session, &mut Vec::new(), |_, exited| exited);
    }

    fn wait_for_processes(
        session: &TerminalSession,
        expected: impl Fn(&[ProcessEvidence]) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match session.try_recv() {
                Ok(TerminalEvent::Processes(evidence)) if expected(&evidence) => return,
                Ok(TerminalEvent::Output(_) | TerminalEvent::Processes(_)) => {}
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
                Ok(TerminalEvent::Exited) | Err(TryRecvError::Disconnected) => {
                    panic!("shell exited before the expected job evidence arrived");
                }
            }
            assert!(
                Instant::now() < deadline,
                "job process evidence did not update"
            );
        }
    }

    fn pid(output: &[u8]) -> Option<u32> {
        let text = String::from_utf8_lossy(output);
        let (_, remaining) = text.split_once("PTY_PID:")?;
        let (value, _) = remaining.split_once(';')?;
        value.parse().ok()
    }

    #[test]
    fn conpty_rejects_invalid_startup_and_resize_dimensions() {
        assert!(geometry(0, 20).is_err());
        assert!(geometry(80, 32_768).is_err());
        let cwd = std::env::current_dir().unwrap();
        let absent = cwd.join("definitely-does-not-exist-conpty-test.exe");
        assert!(matches!(
            TerminalSession::spawn(&absent, &[], &cwd, 80, 24, &CodexHome::Inherit),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn child_environment_distinguishes_inherit_default_and_custom_codex_home() {
        let decode = |block: Vec<u16>| -> Vec<String> {
            block
                .split(|&unit| unit == 0)
                .filter(|slice| !slice.is_empty())
                .map(String::from_utf16_lossy)
                .collect()
        };
        let base = vec![
            (OsString::from("CODEX_HOME"), OsString::from(r"C:\old")),
            (
                OsString::from("CODEX_SQLITE_HOME"),
                OsString::from(r"C:\old-sqlite"),
            ),
            (OsString::from("KEEP"), OsString::from("1")),
        ];

        let inherited = decode(child_environment_from(base.clone(), &CodexHome::Inherit));
        assert!(inherited.iter().any(|entry| entry == r"CODEX_HOME=C:\old"));
        assert!(
            inherited
                .iter()
                .any(|entry| entry == r"CODEX_SQLITE_HOME=C:\old-sqlite")
        );

        let cleared = decode(child_environment_from(base.clone(), &CodexHome::Default));
        assert!(!cleared.iter().any(|entry| entry.starts_with("CODEX_HOME=")));
        assert!(
            !cleared
                .iter()
                .any(|entry| entry.starts_with("CODEX_SQLITE_HOME="))
        );
        assert!(cleared.iter().any(|entry| entry == "KEEP=1"));

        let custom = decode(child_environment_from(
            base,
            &CodexHome::Custom(PathBuf::from(r"C:\Users\demo\.codex-account-b")),
        ));
        assert!(
            custom
                .iter()
                .any(|entry| entry == r"CODEX_HOME=C:\Users\demo\.codex-account-b")
        );
        assert!(
            !custom
                .iter()
                .any(|entry| entry.starts_with("CODEX_SQLITE_HOME="))
        );
    }
}
