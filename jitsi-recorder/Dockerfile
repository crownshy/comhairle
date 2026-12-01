# Multi-stage Dockerfile for jisti-recorder
# Stage 1: Build gst-meet
FROM rustlang/rust:nightly-bookworm AS gst-meet-builder

# Install GStreamer development libraries and dependencies
RUN echo 'Acquire::Retries "5";' > /etc/apt/apt.conf.d/80-retries && \
    echo 'Acquire::http::Timeout "30";' >> /etc/apt/apt.conf.d/80-retries && \
    apt-get update && apt-get install -y --no-install-recommends \
    libgstreamer1.0-dev \
    libgstreamer-plugins-base1.0-dev \
    libgstreamer-plugins-bad1.0-dev \
    gstreamer1.0-plugins-base \
    gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad \
    gstreamer1.0-plugins-ugly \
    gstreamer1.0-libav \
    gstreamer1.0-tools \
    libnice-dev \
    libsrtp2-dev \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Clone and build gst-meet
WORKDIR /build
RUN git clone https://github.com/avstack/gst-meet.git
WORKDIR /build/gst-meet

# gst-meet's CLI unconditionally sends a ReceiverVideoConstraints Colibri
# message right after joining and bails the whole process (.await?) if that
# fails - irrelevant to an audio-only recv-pipeline, but fatal if the
# server's Colibri WebSocket is ever unavailable/broken (observed: JVB's
# bundled Jetty 500s every colibri-ws request with a classpath mismatch,
# NoSuchMethodError on AuthenticationState). Patch it to log and continue
# instead of dying, so recording doesn't hard-depend on that channel.
RUN sed -i '/send_colibri_message(ColibriMessage::ReceiverVideoConstraints/,/\.await?;/{s/\.await?;/.await.ok();/}' gst-meet/src/main.rs

# nice-gst-meet's Candidate::addr() reads sockaddr_in's sin_addr/sin_port
# fields - which the kernel stores in network (big-endian) byte order -
# directly into Rust's SocketAddrV4::new() without converting from network
# to host byte order first. On any little-endian host (effectively all of
# them) this silently reverses the octets of our own local candidate before
# it's embedded in the Jingle session-accept IQ sent to JVB, e.g. our real
# pod IP 192.168.75.33 gets advertised as 33.75.168.192. JVB then sends RTP
# to a bogus address and the recorder receives zero media, with no error
# anywhere - this is why recorded calls joined/stayed connected but nothing
# was ever recorded.
RUN perl -0777 -pi -e 's/self\.inner\.addr\.s\.ip4\.sin_addr\.s_addr\.into\(\),\n(\s*)self\.inner\.addr\.s\.ip4\.sin_port,/std::net::Ipv4Addr::from(u32::from_be(self.inner.addr.s.ip4.sin_addr.s_addr)),\n$1u16::from_be(self.inner.addr.s.ip4.sin_port),/' nice-gst-meet/src/candidate.rs

# The CLI's main() creates the GLib MainLoop but doesn't start running it
# (task::spawn_blocking(move || main_loop.run())) until the very end, after
# conference.join() (which spawns the ICE/Jingle setup), the colibri sends,
# and set_pipeline_state - all awaited sequentially first. libnice's
# connectivity-check retransmission timers are GLib timeout sources on that
# same MainContext, so until the loop actually starts iterating, nothing
# timer-driven ever fires even though synchronous state-change callbacks
# (emitted directly in the ICE agent's C call stack) still appear immediately.
# Observed: ICE state reaches "connecting" right away but never progresses
# to connected/ready, and zero STUN/RTP packets are ever sent. Start the
# loop running immediately after creating it instead of at the end.
RUN perl -0777 -pi -e 's/(let main_loop = glib::MainLoop::new\(None, false\);\n)/$1\n  let main_loop_handle = {\n    let main_loop = main_loop.clone();\n    task::spawn_blocking(move || main_loop.run())\n  };\n/' gst-meet/src/main.rs
RUN perl -0777 -pi -e 's/task::spawn_blocking\(move \|\| main_loop\.run\(\)\)\.await\?;/main_loop_handle.await?;/' gst-meet/src/main.rs

# Bisection diagnostic: confirm whether main() ever actually reaches the
# set_pipeline_state(Playing) call site at all, vs hanging somewhere earlier
# (e.g. a lock held across the ~9-12s Colibri connection-attempt-and-fail
# cycle, since both the explicit CLI-level send_colibri_message call and the
# library's own automatic Colibri setup lock the same jingle_session mutex).
RUN perl -0777 -pi -e 's/(  conference\n    \.set_pipeline_state\(gstreamer::State::Playing\))/  warn!("about to call set_pipeline_state(Playing)");\n$1/' gst-meet/src/main.rs

# set_pipeline_state() requests the state change via call_async and returns
# immediately - it never confirms the pipeline actually reaches PLAYING.
# nicesrc/nicesink are live sources, and the dynamically-built RTP receive
# chain (rtpbin, depayloaders added on pad-added) can get stuck mid-transition
# (e.g. waiting on preroll that a live source never truly provides) without
# raising any error - set_state() returning ASYNC is not an error, just "in
# progress," and nothing here ever waits for or logs the actual outcome.
# Observed: ICE/STUN fully succeeds, pipeline construction completes, but
# zero DTLS handshake packets are ever sent - consistent with the pipeline
# never truly reaching PLAYING. Block briefly on the real state after
# requesting it, both as a diagnostic and because polling state is itself
# often what unblocks a stuck async transition.
RUN perl -0777 -pi -e 's/(self\.pipeline\(\)\.await\?\.call_async\(move \|p\| \{\n\s*if let Err\(e\) = p\.set_state\(state\) \{\n\s*error!\("pipeline set_state: \{:\?\}", e\);\n\s*\}\n)(\s*)\}\);/$1$2  let (result, current, pending) = p.state(Some(gstreamer::ClockTime::from_seconds(10)));\n$2  warn!("pipeline state after set_state({state:?}): result={result:?} current={current:?} pending={pending:?}");\n$2});/' lib-gst-meet/src/conference.rs

# lib-gst-meet's ICE component-state-changed signal is defined in the nice
# bindings but never wired up anywhere, so there is zero log visibility into
# whether ICE connectivity checks ever progress past gathering (state 0 =
# disconnected, 1 = gathering, 2 = connecting, 3 = connected, 4 = ready,
# 5 = failed, per libnice's NiceComponentState). Diagnostic-only addition -
# logs state transitions, doesn't change any behavior.
RUN perl -0777 -pi -e 's/(ice_agent\.connect_candidate_gathering_done\(move \|_agent, candidates\| \{\n\s*debug!\("ICE candidate-gathering-done \{:\?\}", candidates\);\n\s*\}\);\n)/$1\n    ice_agent.connect_component_state_changed(move |_agent, stream_id, component_id, state| {\n      warn!("ICE component state changed: stream={} component={} state={}", stream_id, component_id, state);\n    });\n/' lib-gst-meet/src/jingle.rs

# libnice's keepalive-conncheck property defaults to false, meaning its
# periodic post-nomination keepalives are bare STUN binding *indications* -
# fire-and-forget, no response expected - rather than full binding
# request/response round trips. That's enough to refresh the sender's own
# outbound NAT/conntrack mapping, but generates no reply traffic, so the
# path never gets marked bidirectionally "assured." Observed live
# (2026-11-30): recordings of a room with a participant staying connected
# throughout go permanently and silently dead ~55-60s in - JVB logs an ICE
# connectivity-check timeout for the recorder's selected pair at almost
# exactly that mark, right as libnice's checklist had gone idle after
# terminating a few seconds post-nomination. Enabling keepalive-conncheck
# makes libnice keep sending real, acknowledged connectivity checks for the
# life of the session instead, which should prevent the path from ever
# going cold.
RUN perl -0777 -pi -e 's/(let ice_agent = nice::Agent::new\(&conference\.glib_main_context, nice::Compatibility::Rfc5245\);\n\s*ice_agent\.set_ice_tcp\(false\);\n\s*ice_agent\.set_upnp\(false\);\n)/$1    ice_agent.set_keepalive_conncheck(true);\n/' lib-gst-meet/src/jingle.rs

# lib-gst-meet *also* opens the Colibri channel automatically right after
# every session-accept (lib-gst-meet/src/conference.rs, in the XMPP read
# loop's IQ-result handler) with the same unconditional `?`, independent of
# the CLI-level call above - this is the one that actually kills every
# session a short way in. Make it non-fatal: log and skip the
# colibri-dependent setup (video type message, periodic stats) for this IQ
# instead of propagating the error out of the read loop.
#
# CRITICAL: the unconditional `connected_tx.send(())` that unblocks
# `JitsiConference::join()`'s `rx.await?` sits *after* this whole colibri
# setup block in the original code - an early `return Ok(())` on failure
# (as a naive fix would do) skips it entirely, so join() - and therefore
# all of main(), including set_pipeline_state - hangs forever. Fire that
# same signal here before returning so join() still unblocks. Confirmed via
# diagnostic: ICE/STUN succeeded fully, yet main() never even reached its
# set_pipeline_state call site - this early-return skipping connected_tx was
# the actual reason zero media/DTLS ever happened, not a GStreamer/DTLS bug.
RUN perl -0777 -pi -e 's/let colibri_channel =\s*\n(\s*)ColibriChannel::new\(&colibri_url, self\.tls_insecure\)\.await\?;/let colibri_channel = match ColibriChannel::new(&colibri_url, self.tls_insecure).await {\n$1  Ok(c) => c,\n$1  Err(e) => {\n$1    warn!("Failed to connect Colibri WebSocket, continuing without it: {e:?}");\n$1    if let Some(connected_tx) = self.inner.lock().await.connected_tx.take() {\n$1      connected_tx.send(()).ok();\n$1    }\n$1    return Ok(());\n$1  },\n$1};/' lib-gst-meet/src/conference.rs

# main()'s only shutdown trigger is tokio::signal::ctrl_c(), which is SIGINT
# only - it does not fire on SIGTERM. jisti-recorder's own stop_recording
# (src/main.rs) deliberately SIGTERMs gst-meet as the normal, expected way
# every recording ends (see its own comment there). On an uncaught SIGTERM
# the process dies immediately via the OS default action, so this spawned
# task's graceful path - conference.leave(), which lets the recv-pipeline's
# muxer/encoder flush their buffered audio to the output file - never runs
# at all. Observed: recordings "end prematurely" even when otherwise
# healthy, consistent with whatever's still buffered in opusenc/oggmux at
# the moment of SIGTERM simply never reaching the file. Race ctrl_c()
# against a SIGTERM listener so either one reaches the same graceful path.
RUN perl -0777 -pi -e 's/(  tokio::spawn\(async move \{\n)    ctrl_c\(\)\.await\.unwrap\(\);\n/$1    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())\n      .expect("failed to install SIGTERM handler");\n    tokio::select! {\n      _ = ctrl_c() => {},\n      _ = sigterm.recv() => {},\n    }\n/' gst-meet/src/main.rs

# lib-gst-meet has no cleanup at all for a departing participant's audio/video
# ghost pad or the mixer's dynamically-requested sink pad - on_participant_left
# (conference.rs) is just an empty callback hook for library consumers; nothing
# in the library itself removes anything from the pipeline. The pad-added
# handler below names each participant's ghost pad deterministically
# (`participant_{id}_{media_type}`) and adds it to the sink element's bin.
# When that same participant leaves and later rejoins the same room (new SSRC,
# so pad-added fires again, but the same participant_id), it tries to add a
# SECOND pad with the identical name to the same bin - GStreamer bins require
# unique pad names, so this fails, and the failure is only logged
# (`error!("handling pad-added: ...")`), never propagated. From that point on
# the rejoining participant's audio has no path into the mixer at all.
# Confirmed live (2026-11-30): a recording's audio goes permanently silent
# at the exact moment a participant rejoins the main room from a breakout,
# even though the underlying ICE/RTP connection carrying it stays healthy -
# this is a pipeline-internal bug, not a network one. Fix: before adding the
# new ghost pad, remove any pad already on the bin under that same name.
RUN perl -0777 -pi -e 's/(              let bin: Bin = sink_element\n                \.parent\(\)\n                \.context\("sink element has no parent"\)\?\n                \.downcast\(\)\n                \.map_err\(\|_\| anyhow!\("sink element'"'"'s parent is not a bin"\)\)\?;\n)              bin\.add_pad\(&ghost_pad\)\?;/$1              if let Some(old_pad) = bin.static_pad(&ghost_pad.name()) {\n                debug!("removing stale ghost pad before re-adding: {}", ghost_pad.name());\n                bin.remove_pad(&old_pad)?;\n              }\n              bin.add_pad(&ghost_pad)?;/' lib-gst-meet/src/jingle.rs

# The --recv-pipeline bin (audiomixer "audio" element -> opusenc -> oggmux ->
# filesink, i.e. the entire recording output chain) is only ever added to a
# pipeline ONCE, at startup, via JitsiConference::add_bin() - and it gets
# added into whichever JingleSession's GStreamer pipeline happens to be
# current at that moment (main.rs calls add_bin() right after the first
# session is established). Every subsequent Jingle session-initiate that
# arrives while already connected (JVB/jicofo replacing the Colibri2 session
# for a conference, e.g. when it empties down to a near-empty/single-member
# state and gets reallocated) just does
# `*self.jingle_session.lock().await = Some(JingleSession::initiate(...).await?)`
# with no cleanup of the old session at all. JingleSession::initiate() builds
# a brand new gstreamer::Pipeline each time, so when the OLD JingleSession is
# dropped, the old pipeline's last strong reference goes with it - and since
# the recv-pipeline bin is still parented inside that dying pipeline, GStreamer
# tears it down (or at best orphans it, unparented, outside any running
# pipeline) along with it. The mixer/encoder/muxer/filesink chain is gone or
# inert from that point on, so recording audio goes silent FOREVER, even once
# a healthy new session is established and participants rejoin, because there
# is no code path that ever reconnects the recv-pipeline bin to the new
# session's pipeline. Confirmed live (2026-11-27): main room recording went
# permanently silent for the rest of a 7+ minute call after the host and the
# only other participant both left the main room for the same breakout room
# simultaneously (which empties the main room's bridge session down to zero
# real participants). Fix: track the recv-pipeline bin on JitsiConferenceInner
# when it's first added, and on every session replacement, detach it from the
# old session's pipeline before the old session is dropped, then re-attach it
# to the new session's pipeline once the new session is up.
RUN perl -0777 -pi -e 's/(  participants: HashMap<jid::ResourcePart, Participant>,\n  audio_sink: Option<gstreamer::Element>,\n  video_sink: Option<gstreamer::Element>,\n)/$1  recv_bin: Option<gstreamer::Bin>,\n/' lib-gst-meet/src/conference.rs
RUN perl -0777 -pi -e 's/(        participants: HashMap::new\(\),\n        audio_sink: None,\n        video_sink: None,\n)/$1        recv_bin: None,\n/' lib-gst-meet/src/conference.rs
RUN perl -0777 -pi -e 's/(  pub async fn add_bin\(&self, bin: &gstreamer::Bin\) -> Result<\(\)> \{\n\s*let pipeline = self\.pipeline\(\)\.await\?;\n\s*pipeline\.add\(bin\)\?;\n\s*bin\.sync_state_with_parent\(\)\?;\n)(\s*)Ok\(\(\)\)/$1$2self.inner.lock().await.recv_bin = Some(bin.clone());\n$2Ok(())/' lib-gst-meet/src/conference.rs
RUN perl -0777 -pi -e 's/(                    if from_jid\.resource_str\(\) == "focus" \{\n\s*\/\/ Acknowledge the IQ\n\s*let result_iq = Iq::empty_result\(Jid::Full\(from_jid\.clone\(\)\), iq\.id\.clone\(\)\)\n\s*\.with_from\(Jid::Full\(self\.jid\.clone\(\)\)\);\n\s*self\.xmpp_tx\.send\(result_iq\.into\(\)\)\.await\?;\n\n)(\s*)\*self\.jingle_session\.lock\(\)\.await =\n\s*Some\(JingleSession::initiate\(self, jingle\)\.await\?\);/$1$2let old_pipeline = self.jingle_session.lock().await.as_ref().map(|s| s.pipeline());\n$2let recv_bin = self.inner.lock().await.recv_bin.clone();\n$2if let (Some(old_pipeline), Some(recv_bin)) = (&old_pipeline, &recv_bin) {\n$2  debug!("removing recv pipeline bin from old session pipeline before session replace");\n$2  if let Err(e) = old_pipeline.remove(recv_bin) {\n$2    warn!("failed to remove recv pipeline bin from old session pipeline: {:?}", e);\n$2  }\n$2}\n\n$2*self.jingle_session.lock().await =\n$2  Some(JingleSession::initiate(self, jingle).await?);\n\n$2if let Some(recv_bin) = &recv_bin {\n$2  debug!("re-adding recv pipeline bin to new session pipeline after session replace");\n$2  let new_pipeline = self.pipeline().await?;\n$2  new_pipeline.add(recv_bin)?;\n$2  recv_bin.sync_state_with_parent()?;\n$2}/' lib-gst-meet/src/conference.rs

RUN cargo build --release --bin gst-meet

# Stage 2: Build jisti-recorder
FROM rustlang/rust:nightly-bookworm AS recorder-builder

# Install build dependencies
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Create app directory
WORKDIR /app

# Copy dependency files first for better caching
COPY Cargo.toml ./
COPY src ./src
COPY templates ./templates

# Build the application
RUN cargo build --release

# Stage 3: Runtime image
FROM debian:bookworm-slim

# Install runtime dependencies
RUN apt-get update && apt-get install -y --no-install-recommends \
    gstreamer1.0-plugins-base \
    gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad \
    gstreamer1.0-plugins-ugly \
    gstreamer1.0-libav \
    gstreamer1.0-tools \
    gstreamer1.0-nice \
    libnice10 \
    libsrtp2-1 \
    libssl3 \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*

# Create non-root user
RUN useradd -m -u 1000 recorder && \
    mkdir -p /tmp/jitsi-recordings && \
    chown -R recorder:recorder /tmp/jitsi-recordings

# Copy binaries from builders
COPY --from=gst-meet-builder /build/gst-meet/target/release/gst-meet /usr/local/bin/gst-meet
COPY --from=recorder-builder /app/target/release/jisti-recorder /usr/local/bin/jisti-recorder

# Set permissions
RUN chmod +x /usr/local/bin/gst-meet /usr/local/bin/jisti-recorder

# Switch to non-root user
USER recorder

# Set working directory
WORKDIR /home/recorder

# Expose port
EXPOSE 3001

# Environment variables (can be overridden)
ENV RUST_LOG=info \
    PORT=3001 \
    JITSI_WEBSOCKET_URL=wss://jitsi.comhairle.scot/xmpp-websocket \
    GST_MEET_PATH=/usr/local/bin/gst-meet \
    RECORDINGS_DIR=/tmp/jitsi-recordings

# Health check
HEALTHCHECK --interval=30s --timeout=10s --start-period=5s --retries=3 \
    CMD curl -f http://localhost:3001/recordings || exit 1

# Run the application
CMD ["/usr/local/bin/jisti-recorder"]
