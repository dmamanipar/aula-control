//! Decide cuándo abrir la aplicación del alumno en cada sesión. No llama a Windows:
//! eso lo hace quien implemente [`Sessions`].

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::{Duration, Instant};

/// Separación mínima entre dos arranques en la misma sesión.
const RETRY: Duration = Duration::from_secs(2);
/// Tras varios cierres seguidos se espera más, sin llegar a dejar el equipo sin agente.
const SLOW_RETRY: Duration = Duration::from_secs(10);
const QUICK_EXITS: u32 = 5;
/// Un programa que aguanta este tiempo no cuenta como cierre inmediato.
const STABLE: Duration = Duration::from_secs(30);

pub trait Process {
    fn running(&mut self) -> bool;
    fn kill(&mut self);
}

pub trait Sessions {
    type Process: Process;
    /// Sesiones con un usuario delante.
    fn active(&mut self) -> io::Result<BTreeSet<u32>>;
    fn start(&mut self, session: u32) -> io::Result<Self::Process>;
}

struct Slot<P> {
    process: Option<P>,
    started: Option<Instant>,
    quick_exits: u32,
}

impl<P> Default for Slot<P> {
    fn default() -> Self {
        Self {
            process: None,
            started: None,
            quick_exits: 0,
        }
    }
}

pub struct Supervisor<S: Sessions> {
    sessions: S,
    slots: BTreeMap<u32, Slot<S::Process>>,
}

impl<S: Sessions> Supervisor<S> {
    pub fn new(sessions: S) -> Self {
        Self {
            sessions,
            slots: BTreeMap::new(),
        }
    }

    /// Una vuelta de vigilancia. Devuelve los fallos al listar o arrancar.
    pub fn step(&mut self, now: Instant) -> Vec<io::Error> {
        let active = match self.sessions.active() {
            Ok(active) => active,
            Err(e) => return vec![e],
        };
        // Se olvida una sesión cuando ya no está activa y su programa terminó.
        self.slots.retain(|id, slot| {
            active.contains(id) || slot.process.as_mut().is_some_and(Process::running)
        });
        let mut errors = Vec::new();
        for id in active {
            let slot = self.slots.entry(id).or_default();
            if let Some(process) = slot.process.as_mut() {
                if process.running() {
                    continue;
                }
                slot.process = None;
                let lasted = slot.started.map_or(STABLE, |at| now - at);
                slot.quick_exits = if lasted < STABLE {
                    slot.quick_exits + 1
                } else {
                    0
                };
            }
            let wait = if slot.quick_exits >= QUICK_EXITS {
                SLOW_RETRY
            } else {
                RETRY
            };
            if slot.started.is_some_and(|at| now - at < wait) {
                continue;
            }
            slot.started = Some(now);
            match self.sessions.start(id) {
                Ok(process) => slot.process = Some(process),
                Err(e) => errors.push(e),
            }
        }
        errors
    }

    /// Cierra lo que se haya abierto, al detener el servicio.
    pub fn stop(&mut self) {
        for slot in self.slots.values_mut() {
            if let Some(process) = slot.process.as_mut() {
                process.kill();
            }
        }
        self.slots.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct World {
        active: BTreeSet<u32>,
        alive: BTreeSet<u32>,
        starts: Vec<u32>,
    }

    struct Fake(Rc<RefCell<World>>);
    struct FakeProcess(Rc<RefCell<World>>, u32);

    impl Process for FakeProcess {
        fn running(&mut self) -> bool {
            self.0.borrow().alive.contains(&self.1)
        }
        fn kill(&mut self) {
            self.0.borrow_mut().alive.remove(&self.1);
        }
    }

    impl Sessions for Fake {
        type Process = FakeProcess;
        fn active(&mut self) -> io::Result<BTreeSet<u32>> {
            Ok(self.0.borrow().active.clone())
        }
        fn start(&mut self, session: u32) -> io::Result<FakeProcess> {
            let mut world = self.0.borrow_mut();
            world.starts.push(session);
            world.alive.insert(session);
            Ok(FakeProcess(self.0.clone(), session))
        }
    }

    #[test]
    fn each_user_gets_one_agent_that_comes_back_if_closed() {
        let world = Rc::new(RefCell::new(World::default()));
        let mut supervisor = Supervisor::new(Fake(world.clone()));
        let t0 = Instant::now();
        let at = |seconds| t0 + Duration::from_secs(seconds);

        supervisor.step(at(0));
        assert!(world.borrow().starts.is_empty());
        world.borrow_mut().active.extend([1, 2]);
        supervisor.step(at(0));
        supervisor.step(at(5));
        assert_eq!(world.borrow().starts, [1, 2]);

        // El alumno cierra el programa: vuelve a abrirse.
        world.borrow_mut().alive.remove(&1);
        supervisor.step(at(60));
        assert_eq!(world.borrow().starts, [1, 2, 1]);

        // Al detener el servicio no queda ninguno abierto.
        supervisor.stop();
        assert!(world.borrow().alive.is_empty());
    }

    #[test]
    fn repeated_crashes_are_retried_more_slowly() {
        let world = Rc::new(RefCell::new(World::default()));
        let mut supervisor = Supervisor::new(Fake(world.clone()));
        world.borrow_mut().active.insert(1);
        let t0 = Instant::now();
        for second in 0..60 {
            supervisor.step(t0 + Duration::from_secs(second));
            world.borrow_mut().alive.clear();
        }
        // Cada 3 s al principio y cada 10 s después: ni un bucle ni un abandono.
        let starts = world.borrow().starts.len();
        assert!((8..=11).contains(&starts), "{starts} arranques");
    }
}
