//! Capturing the shared program's sound, and only its sound, with WASAPI's
//! process loopback (Windows 10 version 2004 and later): other programs
//! and the system's sounds stay out of the stream.

#![allow(unsafe_code)] // Windows APIs

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceCompletionHandler, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVE_FORMAT_PCM, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, IUnknown, Interface};

/// The captured sound's rate (stereo, 16-bit).
pub(crate) const SAMPLE_RATE: u32 = 48_000;
/// The capture buffer: short, so sound is not held back.
const BUFFER_100NS: i64 = 200_000;
/// How long activation may take.
const ACTIVATION_PATIENCE: Duration = Duration::from_secs(5);
/// The most sound kept when nobody takes it (half a second).
const MAX_KEPT: usize = SAMPLE_RATE as usize;

/// Capturing a process's sound on a thread of its own.
#[derive(Debug)]
pub(crate) struct Sound {
    samples: Arc<Mutex<Vec<i16>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Sound {
    /// Captures the sound of process `pid` and the processes it starts.
    pub(crate) fn start(pid: u32) -> Result<Self> {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (started, result) = mpsc::channel();
        let thread = {
            let samples = samples.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("program sound".into())
                .spawn(move || {
                    // SAFETY: this thread's own COM apartment, left below.
                    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                    match Stream::open(pid) {
                        Ok(stream) => {
                            let _ = started.send(Ok(()));
                            if let Err(error) = stream.run(&samples, &stop) {
                                tracing::warn!(%error, "the program's sound stopped");
                            }
                        }
                        Err(error) => {
                            let _ = started.send(Err(error));
                        }
                    }
                    if com {
                        // SAFETY: matches the successful CoInitializeEx.
                        unsafe { CoUninitialize() };
                    }
                })?
        };
        result
            .recv_timeout(ACTIVATION_PATIENCE * 2)
            .context("the program's sound did not start")??;
        tracing::info!(pid, "capturing the program's sound");
        Ok(Self {
            samples,
            stop,
            thread: Some(thread),
        })
    }

    /// Takes the sound captured since the last call (interleaved stereo).
    pub(crate) fn take(&self, into: &mut Vec<i16>) {
        let mut samples = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        into.append(&mut samples);
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Tells the waiting thread that activation finished.
mod activated {
    // The `implement` macro's own code.
    #![allow(clippy::ref_as_ptr, clippy::inline_always)]

    use std::sync::mpsc;

    use windows::Win32::Media::Audio::{
        IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
        IActivateAudioInterfaceCompletionHandler_Impl,
    };
    use windows::core::{Ref, implement};

    #[implement(IActivateAudioInterfaceCompletionHandler)]
    pub(super) struct Activated(pub(super) mpsc::Sender<()>);

    impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
        fn ActivateCompleted(
            &self,
            _operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
    }
}
use activated::Activated;

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: HANDLE,
}

impl Stream {
    fn open(pid: u32) -> Result<Self> {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        // Never cleared: dropping it would free `params`, which is ours.
        let variant = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: u32::try_from(size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>())?,
                            pBlobData: (&raw mut params).cast(),
                        },
                    },
                }),
            },
        });
        let (done, finished) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(done).into();
        // SAFETY: `variant` and `params` outlive the call, which copies them.
        let operation = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&raw const *variant),
                &handler,
            )
        }
        .context("this Windows cannot capture one program's sound (it needs Windows 10 2004 or later)")?;
        finished
            .recv_timeout(ACTIVATION_PATIENCE)
            .context("capturing the program's sound did not start in time")?;
        let mut status = HRESULT(0);
        let mut activated: Option<IUnknown> = None;
        // SAFETY: activation finished; out-pointers are ours.
        unsafe { operation.GetActivateResult(&raw mut status, &raw mut activated) }?;
        status.ok().context("cannot capture the program's sound")?;
        let client: IAudioClient = activated.context("no audio client")?.cast()?;

        let format = WAVEFORMATEX {
            wFormatTag: u16::try_from(WAVE_FORMAT_PCM)?,
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: a plain PCM format; the event handle is ours.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                BUFFER_100NS,
                0,
                &raw const format,
                None,
            )?;
            let event = CreateEventW(None, false, false, None)?;
            client.SetEventHandle(event)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            Ok(Self {
                client,
                capture,
                event,
            })
        }
    }

    fn run(&self, samples: &Mutex<Vec<i16>>, stop: &AtomicBool) -> Result<()> {
        // SAFETY: an initialized client.
        unsafe { self.client.Start() }?;
        while !stop.load(Ordering::Relaxed) {
            // SAFETY: our own event.
            if unsafe { WaitForSingleObject(self.event, 100) } != WAIT_OBJECT_0 {
                continue;
            }
            loop {
                // SAFETY: an started capture client.
                let pending = unsafe { self.capture.GetNextPacketSize() }?;
                if pending == 0 {
                    break;
                }
                self.read_packet(samples)?;
            }
        }
        // SAFETY: as above.
        unsafe { self.client.Stop() }?;
        Ok(())
    }

    fn read_packet(&self, samples: &Mutex<Vec<i16>>) -> Result<()> {
        let mut data = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        // SAFETY: out-pointers are ours; the buffer is released below.
        unsafe {
            self.capture
                .GetBuffer(&raw mut data, &raw mut frames, &raw mut flags, None, None)?;
        }
        let count = frames as usize * 2;
        {
            let mut kept = samples.lock().unwrap_or_else(PoisonError::into_inner);
            if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                let len = kept.len() + count;
                kept.resize(len, 0);
            } else {
                // SAFETY: the packet holds `frames` stereo 16-bit frames (WASAPI
                // buffers are aligned).
                #[allow(clippy::cast_ptr_alignment)]
                kept.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<i16>(), count) });
            }
            // Nobody took it for long: keep only the newest.
            if kept.len() > MAX_KEPT {
                let extra = kept.len() - MAX_KEPT;
                kept.drain(..extra);
            }
        }
        // SAFETY: releases what GetBuffer gave.
        unsafe { self.capture.ReleaseBuffer(frames) }?;
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: our own event, closed once.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captures two seconds of the process in `OVERLAN_TEST_PID`.
    #[test]
    #[ignore = "needs a process playing sound"]
    #[allow(clippy::print_stdout)] // a report for the person running it
    fn real_capture() -> Result<()> {
        let pid: u32 = std::env::var("OVERLAN_TEST_PID")?.parse()?;
        let sound = Sound::start(pid)?;
        std::thread::sleep(Duration::from_secs(2));
        let mut samples = Vec::new();
        sound.take(&mut samples);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        println!("{} samples, peak {peak}", samples.len());
        Ok(())
    }
}
