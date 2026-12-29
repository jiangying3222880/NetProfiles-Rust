use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;

fn main() -> windows::core::Result<()> {
    let mgr = Manager::RequestAsync()?.get()?;
    let sessions = mgr.GetSessions()?;
    let n = sessions.Size()?;
    println!("SMTC sessions: {n}");
    for i in 0..n {
        let s = sessions.GetAt(i)?;
        let aumid = s.SourceAppUserModelId()?.to_string();
        let props = s.TryGetMediaPropertiesAsync()?.get()?;
        let info = s.GetPlaybackInfo()?;
        let tl = s.GetTimelineProperties()?;
        let pos = tl.Position()?.Duration as f64 / 10_000_000.0;
        let end = tl.EndTime()?.Duration as f64 / 10_000_000.0;
        let thumb = props.Thumbnail().is_ok();
        let ctrl = info.Controls()?;
        println!("--- [{i}] AUMID: {aumid}");
        println!(
            "  Title: {:?} | Artist: {:?} | Album: {:?}",
            props.Title().ok().map(|h| h.to_string()),
            props.Artist().ok().map(|h| h.to_string()),
            props.AlbumTitle().ok().map(|h| h.to_string())
        );
        println!(
            "  Thumbnail: {thumb} | Status: {:?} | Pos: {pos:.1}s / End: {end:.1}s",
            info.PlaybackStatus().ok()
        );
        println!(
            "  Can: play_pause={:?} next={:?} prev={:?} seek={:?}",
            ctrl.IsPlayPauseToggleEnabled().ok(),
            ctrl.IsNextEnabled().ok(),
            ctrl.IsPreviousEnabled().ok(),
            ctrl.IsPlaybackPositionEnabled().ok()
        );
    }
    Ok(())
}
