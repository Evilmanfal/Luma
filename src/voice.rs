//! Voice clipping (Medal AI's "Medal, clip that"): Windows' own offline
//! speech recognizer listens for one phrase and saves a clip when it hears
//! it. Only that phrase is matched (a tiny grammar), nothing is sent online.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use windows::core::HSTRING;
use windows::Foundation::TypedEventHandler;
use windows::Media::SpeechRecognition::*;
use windows::Storage::StorageFile;

pub struct VoiceClipper {
    stop: Arc<AtomicBool>,
}

impl Drop for VoiceClipper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn grammar(phrase: &str) -> String {
    let p = phrase.replace('&', "and").replace('<', "").replace('>', "");
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<grammar version="1.0" xml:lang="en-US" root="clip" xmlns="http://www.w3.org/2001/06/grammar" tag-format="semantics/1.0">
  <rule id="clip" scope="public"><one-of><item>{p}</item><item>clip that</item></one-of></rule>
</grammar>"#
    )
}

/// Starts listening; `on_phrase` runs (on a background thread) each time the phrase is heard.
/// Errors if Windows speech recognition isn't available (language pack / mic privacy setting).
pub fn start(phrase: &str, on_phrase: impl Fn() + Send + Sync + 'static) -> Result<VoiceClipper> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let phrase = phrase.to_string();
    let stop2 = stop.clone();
    std::thread::Builder::new()
        .name("luma-voice".into())
        .spawn(move || {
            crate::capture::mf::init_thread();
            let setup = || -> Result<(SpeechRecognizer, SpeechContinuousRecognitionSession)> {
                let path = crate::paths::data_dir().join("voice-grammar.xml");
                std::fs::write(&path, grammar(&phrase))?;
                let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get()?;
                let rec = SpeechRecognizer::new()?;
                let c = SpeechRecognitionGrammarFileConstraint::Create(&file)?;
                rec.Constraints()?.Append(&c)?;
                let compiled = rec.CompileConstraintsAsync()?.get()?;
                if compiled.Status()? != SpeechRecognitionResultStatus::Success {
                    return Err(anyhow!("Windows couldn't set up speech recognition ({:?})", compiled.Status()?));
                }
                let session = rec.ContinuousRecognitionSession()?;
                let cb = Arc::new(on_phrase);
                session.ResultGenerated(&TypedEventHandler::new(move |_, args: windows::core::Ref<'_, SpeechContinuousRecognitionResultGeneratedEventArgs>| {
                    if let Some(a) = args.as_ref() {
                        let r = a.Result()?;
                        let good = r.Status()? == SpeechRecognitionResultStatus::Success
                            && matches!(r.Confidence()?, SpeechRecognitionConfidence::High | SpeechRecognitionConfidence::Medium);
                        if good {
                            cb();
                        }
                    }
                    Ok(())
                }))?;
                session.StartAsync()?.get()?;
                Ok((rec, session))
            };
            match setup() {
                Ok((_rec, session)) => {
                    let _ = ready_tx.send(Ok(()));
                    while !stop2.load(Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    if let Ok(op) = session.StopAsync() {
                        let _ = op.get();
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("{e:#}")));
                }
            }
        })?;
    match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(VoiceClipper { stop }),
        Ok(Err(e)) => Err(anyhow!(e)),
        Err(_) => Err(anyhow!("speech recognition didn't start")),
    }
}
