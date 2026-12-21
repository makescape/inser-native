//! Les références opaques du fil privé ne désignent que les poignées de cette place.
//! Toutes les transitions ont lieu sous Host::state.
use super::*;
use barrier::{Barrier, Detached, Permit, Proof, Read, Receipt, Scope, Subscription};

struct Handle<T> {
    key: String,
    value: T,
}

impl<T> Handle<T> {
    fn matches(&self, key: Option<&str>) -> bool {
        key.is_some_and(|key| same_secret(key, &self.key))
    }
}

pub(super) struct Witness {
    pub(super) client: [u8; 32],
    proof: Handle<Proof>,
    detached: Detached,
}

pub(super) struct Seat {
    pub(super) client: [u8; 32],
    gate: Barrier,
    subscription: Option<Subscription>,
    receipt: Option<Handle<Receipt>>,
    proof: Option<Handle<Proof>>,
    permit: Option<Handle<Permit>>,
}

impl Seat {
    pub(super) fn new(scope: Scope) -> Self {
        Self {
            client: scope.client, gate: Barrier::new(scope), subscription: None,
            receipt: None, proof: None, permit: None,
        }
    }

    pub(super) fn reset(&mut self) {
        if let Some(sub) = self.subscription.take() {
            self.gate.revoke(&sub);
        }
        self.receipt = None;
        self.proof = None;
        self.permit = None;
    }

    pub(super) fn allows(&self, key: Option<&str>) -> bool {
        self.permit.as_ref().is_some_and(|p| p.matches(key) && self.gate.allows(&p.value))
    }

    fn witness(self) -> Option<Witness> {
        Some(Witness { client: self.client, proof: self.proof?, detached: self.gate.detach()? })
    }

    pub(super) fn publish(&mut self, seq: u64, line: &Line, out: &SyncSender<Outgoing>) -> bool {
        let Some(sub) = &self.subscription else { return true };
        self.gate.event(sub, seq) && out.try_send(line.clone().into()).is_ok()
    }

    fn deliver(&mut self, sub: &Subscription) -> Result<String, String> {
        let key = new_token()?;
        let value = self.gate.delivered(sub).ok_or_else(reread)?;
        self.receipt = Some(Handle { key: key.clone(), value });
        Ok(key)
    }

    fn apply(&mut self, cursor: u64) -> Result<Value, String> {
        let key = new_token()?;
        let permit_key = new_token()?;
        let receipt = self.receipt.as_ref().ok_or_else(reread)?;
        let (proof, permit) = self.gate.applied(&receipt.value, cursor).ok_or_else(reread)?;
        self.proof = Some(Handle { key: key.clone(), value: proof });
        self.permit = permit.map(|value| Handle { key: permit_key, value });
        Ok(json!({ "proof": key, "permit": self.permit.as_ref().map(|p| &p.key) }))
    }

    fn advance(&mut self, request: &Value) -> Result<Value, String> {
        let proof = self.proof.as_ref().filter(|p| p.matches(request["proof"].as_str())).ok_or_else(reread)?;
        let seq = request["cursor"].as_u64().ok_or_else(reread)?;
        let key = new_token()?;
        let value = self.gate.advance(&proof.value, seq).ok_or_else(reread)?;
        self.proof = Some(Handle { key: key.clone(), value });
        Ok(json!({ "proof": key }))
    }
}

impl Slot {
    // Une révocation déclenchée par une autre connexion doit être visible
    // entre les événements déjà publiés et toute souscription suivante.
    pub(super) fn revoke_feed(&mut self) {
        if self.seat.subscription.is_some() {
            self.seat.reset();
            if self.out.try_send(encode(&json!({ "service": "revoked" })).into()).is_err() {
                let _ = self.stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

impl State {
    pub(super) fn leave(&mut self, id: u64, limit: usize) {
        let Some(slot) = self.clients.remove(&id) else { return };
        if self.writer == Some(id) {
            self.writer = None;
        }
        self.detached.retain(|w| w.client != slot.seat.client);
        if let Some(witness) = slot.seat.witness() {
            self.detached.push_back(witness);
            while self.detached.len() > limit {
                self.detached.pop_front();
            }
        }
    }

    fn invalidate_foreign(&mut self, id: u64, key: Option<&str>) {
        let Some(key) = key else { return };
        for (other, slot) in &mut self.clients {
            if *other != id && slot.seat.proof.as_ref().is_some_and(|p| p.matches(Some(key))) {
                slot.revoke_feed();
            }
        }
        self.detached.retain(|w| !w.proof.matches(Some(key)));
    }

    // Une tentative consomme le témoin du client, même en cas d'instantané,
    // de rôle différent ou de preuve étrangère. Une preuve détournée est brûlée.
    pub(super) fn begin(&mut self, host: &Host, id: u64, call: u64, request: &Value) -> Result<(Subscription, Read), String> {
        let client = self.clients.get(&id).ok_or_else(reread)?.seat.client;
        let key = request["proof"].as_str();
        let own = self.detached.iter().position(|w| w.client == client)
            .and_then(|pos| self.detached.remove(pos));
        self.invalidate_foreign(id, key);
        let slot = self.clients.get_mut(&id).ok_or_else(reread)?;
        let seat = &mut slot.seat;
        seat.reset();
        let resume = own.filter(|w| w.proof.matches(key) && request["service"] == "events"
            && request["generation"].as_u64() == Some(self.record.generation));
        let (detached, proof) = resume.map(|w| (w.detached, w.proof.value)).unzip();
        let (sub, read) = seat.gate.subscribe(
            self.cursor, detached.zip(proof.as_ref()),
            self.journal.iter().map(|(seq, _)| *seq),
        ).ok_or_else(reread)?;
        seat.subscription = Some(sub.clone());
        let after = match read {
            Read::Snapshot => self.cursor,
            Read::Replay { after } => after,
        };
        if slot.out.try_send(encode(&json!({ "feed": call, "after": after })).into()).is_err() {
            host.drop_client(self, id);
            return Err(reread());
        }
        Ok((sub, read))
    }

    pub(super) fn change(&mut self, id: u64, action: &str, request: &Value) -> Result<Value, String> {
        if action == "advance" {
            self.invalidate_foreign(id, request["proof"].as_str());
        }
        let seat = &mut self.clients.get_mut(&id).ok_or_else(reread)?.seat;
        if !seat.receipt.as_ref().is_some_and(|r| r.matches(request["receipt"].as_str())) {
            return Err(reread());
        }
        match action {
            "applied" | "advance" => {
                let result = if action == "advance" {
                    seat.advance(request)
                } else if let Some(cursor) = request["cursor"].as_u64() {
                    // Les événements émis entre livraison et attestation peuvent
                    // encore être appliqués sur ce flux. Une avance est impossible.
                    if cursor < self.cursor && seat.proof.is_none() {
                        return Err(tr(
                            "Apply the remaining events before confirming.",
                            "Applique les événements restants avant de confirmer.",
                        ).into());
                    }
                    seat.apply(cursor)
                } else {
                    Err(reread())
                };
                if result.is_err() {
                    seat.reset();
                }
                result
            }
            "revoke" => {
                seat.reset();
                Ok(json!(true))
            }
            "promote" => {
                let sub = seat.subscription.as_ref().ok_or_else(reread)?;
                if self.stopping || !seat.gate.promote(sub, &mut self.writer) {
                    return Err(tr("Cannot take over this profile.", "Impossible de prendre la main sur ce profil.").into());
                }
                seat.reset();
                Ok(json!(true))
            }
            _ => Err(reread()),
        }
    }
}

impl Host {
    pub(super) fn transition(&self, client: u64, call: u64, action: &str, request: &Value, out: &SyncSender<Outgoing>) {
        let mut state = lock(&self.state);
        let result = if self.ending.load(Ordering::SeqCst) {
            Err(reread())
        } else {
            state.change(client, action, request)
        };
        let reply = match result {
            Ok(value) if matches!(action, "applied" | "promote") => {
                json!({ "id": call, "result": value, "effects": state.effects() })
            }
            Ok(value) => json!({ "id": call, "result": value }),
            Err(reason) => json!({ "id": call, "error": reason }),
        };
        if out.try_send(encode(&reply).into()).is_err() {
            self.drop_client(&mut state, client);
        }
    }

    pub(super) fn replay(&self, client: u64, call: u64, request: &Value, out: &SyncSender<Outgoing>) {
        let mut state = lock(&self.state);
        let cursor = state.cursor;
        let result = state.begin(self, client, call, request).and_then(|(sub, read)| {
            let Read::Replay { after } = read else {
                state.clients.get_mut(&client).ok_or_else(reread)?.seat.reset();
                return Ok(json!({ "resync": true }));
            };
            for (_, line) in state.journal.iter().filter(|(seq, _)| *seq > after) {
                if out.try_send(line.clone().into()).is_err() {
                    self.drop_client(&mut state, client);
                    return Err(reread());
                }
            }
            let seat = &mut state.clients.get_mut(&client).ok_or_else(reread)?.seat;
            let receipt = seat.deliver(&sub).inspect_err(|_| seat.reset())?;
            Ok(json!({ "replayed": cursor - after, "receipt": receipt }))
        });
        let reply = match result {
            Ok(value) if value["resync"] == true => json!({ "id": call, "result": value, "cursor": cursor }),
            Ok(value) => json!({ "id": call, "result": value, "cursor": cursor, "effects": state.effects() }),
            Err(reason) => json!({ "id": call, "error": reason }),
        };
        if out.try_send(encode(&reply).into()).is_err() {
            self.drop_client(&mut state, client);
        }
    }

    pub(super) fn snapshot(&self, client: u64, call: u64, sub: Subscription, cursor: u64, params: Value) -> Value {
        let outcome = self.daemon.call_within("subscribe", params, self.limits.call).and_then(|r| r);
        let mut state = lock(&self.state);
        let Some(slot) = state.clients.get_mut(&client) else { return json!({ "id": call, "error": reread() }) };
        let seat = &mut slot.seat;
        if !seat.gate.current(&sub) {
            return json!({ "id": call, "error": reread() });
        }
        match outcome.and_then(|snapshot| seat.deliver(&sub).map(|key| (snapshot, key))) {
            Ok((snapshot, key)) => {
                let effects = state.effects();
                drop(state);
                self.watch_cards(&snapshot);
                json!({ "id": call, "result": snapshot, "cursor": cursor, "receipt": key, "effects": effects })
            }
            Err(reason) => {
                seat.reset();
                json!({ "id": call, "error": reason })
            }
        }
    }
}
