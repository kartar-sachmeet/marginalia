//! One side's live board: what it draws goes onto its board and over the link;
//! what arrives from the other side goes onto the board too. The tablet view
//! and the computer's window are thin shells around this.

use super::link::Link;
use super::{Applied, Board, Change, IdMaker, PenColor, BOARD_PEN_WIDTH};
#[cfg(feature = "emulator")]
use super::BoardImage;
use crate::geometry::Point;
#[cfg(feature = "emulator")]
use crate::geometry::Rect;
use crate::ink::StrokePoint;

pub struct Session {
    board: Board,
    ids: IdMaker,
    /// This side's strokes, newest last, for undo.
    mine: Vec<String>,
    /// The stroke the pen is drawing now.
    drawing: Option<String>,
    link: Option<Link>,
    /// What this side made since connecting, until the other side's whole
    /// board arrives: those changes are already on their way over there.
    made_since_connect: Vec<String>,
    unsaved: bool,
    /// The pen both sides write with.
    pen: PenColor,
}

impl Session {
    /// `side` marks this side's ids: 't' for the tablet, 'd' for the desktop.
    pub fn new(board: Board, side: char) -> Self {
        Self { board, ids: IdMaker::new(side), mine: Vec::new(), drawing: None, link: None, made_since_connect: Vec::new(), unsaved: false, pen: PenColor::default() }
    }

    pub fn board(&self) -> &Board {
        &self.board
    }

    /// Starts talking to the other side; the tablet, which keeps the board,
    /// sends the whole board first.
    pub fn connect(&mut self, link: Link, send_board: bool) {
        if send_board {
            link.send(Change::Snapshot(self.board.clone()));
            link.send(Change::Pen { color: self.pen });
        }
        self.made_since_connect.clear();
        self.link = Some(link);
    }

    pub fn is_connected(&self) -> bool {
        self.link.as_ref().is_some_and(Link::is_alive)
    }

    pub fn pen(&self) -> PenColor {
        self.pen
    }

    /// Picks the pen on both sides.
    pub fn pick_pen(&mut self, color: PenColor) {
        self.pen = color;
        if let Some(link) = &self.link {
            link.send(Change::Pen { color });
        }
    }

    pub fn begin_stroke(&mut self, at: Point, pressure: f32) -> Applied {
        let id = self.ids.make();
        self.drawing = Some(id.clone());
        self.mine.push(id.clone());
        self.made_since_connect.push(id.clone());
        self.commit(Change::Begin { id, color: self.pen, width: BOARD_PEN_WIDTH, point: StrokePoint { x: at.x, y: at.y, pressure } })
    }

    pub fn extend_stroke(&mut self, at: Point, pressure: f32) -> Applied {
        let Some(id) = self.drawing.clone() else { return Applied::Nothing };
        self.commit(Change::Extend { id, points: vec![StrokePoint { x: at.x, y: at.y, pressure }] })
    }

    pub fn end_stroke(&mut self) {
        self.drawing = None;
    }

    /// Removes the strokes the eraser at `at` touches; whether any were.
    pub fn erase(&mut self, at: Point, radius: f32) -> bool {
        let ids = self.board.strokes_near(at, radius);
        if ids.is_empty() {
            return false;
        }
        self.commit(Change::Remove { ids });
        true
    }

    /// Takes back this side's newest stroke that is still on the board.
    pub fn undo(&mut self) -> bool {
        while let Some(id) = self.mine.pop() {
            if self.board.stroke(&id).is_some() {
                self.commit(Change::Remove { ids: vec![id] });
                return true;
            }
        }
        false
    }

    pub fn scroll_to(&mut self, top: f32) {
        let top = top.clamp(0.0, self.board.max_top());
        if top != self.board.top {
            self.commit(Change::Scroll { top });
        }
    }

    /// Pictures come from the computer's clipboard.
    #[cfg(feature = "emulator")]
    pub fn add_image(&mut self, rect: Rect, png: Vec<u8>) -> String {
        let id = self.ids.make();
        self.made_since_connect.push(id.clone());
        self.commit(Change::AddImage(BoardImage { id: id.clone(), rect, png }));
        id
    }

    /// Pictures come from the computer's clipboard.
    #[cfg(feature = "emulator")]
    pub fn move_image(&mut self, id: &str, rect: Rect) {
        self.commit(Change::MoveImage { id: id.to_owned(), rect });
    }

    /// Pictures come from the computer's clipboard.
    #[cfg(feature = "emulator")]
    pub fn remove(&mut self, id: &str) {
        self.commit(Change::Remove { ids: vec![id.to_owned()] });
    }

    /// Applies what the other side sent since the last call.
    pub fn receive(&mut self) -> Vec<Applied> {
        let Some(link) = &self.link else { return Vec::new() };
        let changes = link.received();
        if changes.iter().any(|change| !matches!(change, Change::Pen { .. })) {
            self.unsaved = true;
        }
        changes
            .into_iter()
            .map(|change| match change {
                Change::Snapshot(board) => self.adopt(board),
                Change::Pen { color } => {
                    self.pen = color;
                    Applied::Redraw
                }
                change => self.board.apply(change),
            })
            .collect()
    }

    /// Takes the other side's whole board, keeping what this side made since
    /// connecting (the other side gets those right after its snapshot).
    fn adopt(&mut self, mut board: Board) -> Applied {
        for id in self.made_since_connect.drain(..) {
            if let Some(stroke) = self.board.stroke(&id).filter(|_| board.stroke(&id).is_none()) {
                board.strokes.push(stroke.clone());
            }
            if let Some(image) = self.board.images.iter().find(|i| i.id == id && !board.images.iter().any(|b| b.id == id)) {
                board.images.push(image.clone());
            }
        }
        self.board.apply(Change::Snapshot(board))
    }

    /// Whether the board changed since the last call (for saving).
    pub fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    fn commit(&mut self, change: Change) -> Applied {
        if let Some(link) = &self.link {
            link.send(change.clone());
        }
        self.unsaved = true;
        self.board.apply(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_takes_back_only_this_sides_strokes() {
        let mut session = Session::new(Board::default(), 't');
        session.begin_stroke(Point::new(10.0, 10.0), 0.5);
        session.extend_stroke(Point::new(20.0, 20.0), 0.5);
        session.end_stroke();
        session.pick_pen(PenColor::Green);
        session.begin_stroke(Point::new(500.0, 500.0), 0.5);
        session.end_stroke();
        assert_eq!(session.board().strokes.len(), 2);
        assert!(session.undo());
        assert_eq!(session.board().strokes[0].color, PenColor::White);
        assert!(session.erase(Point::new(20.0, 20.0), 10.0));
        assert!(!session.undo(), "the erased stroke is gone already");
        assert!(session.take_unsaved());
    }

    #[test]
    fn scrolling_stops_a_screen_past_the_content() {
        let mut session = Session::new(Board::default(), 'd');
        session.begin_stroke(Point::new(10.0, 3000.0), 0.5);
        session.scroll_to(99_999.0);
        assert_eq!(session.board().top, 3000.0);
        session.scroll_to(-50.0);
        assert_eq!(session.board().top, 0.0);
    }

    #[test]
    fn a_pen_picked_on_either_side_is_picked_on_both() {
        use std::net::{Ipv4Addr, TcpListener, TcpStream};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let far = listener.accept().unwrap().0;
        let (mut tablet, mut computer) = (Session::new(Board::default(), 't'), Session::new(Board::default(), 'd'));
        let receive = |session: &mut Session, wanted: PenColor| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while session.pen() != wanted {
                assert!(std::time::Instant::now() < deadline, "the pen never arrived");
                session.receive();
            }
        };
        tablet.pick_pen(PenColor::Yellow);
        computer.connect(Link::over(near).unwrap(), false);
        tablet.connect(Link::over(far).unwrap(), true);
        receive(&mut computer, PenColor::Yellow);
        computer.pick_pen(PenColor::Blue);
        receive(&mut tablet, PenColor::Blue);
        tablet.begin_stroke(Point::new(1.0, 1.0), 0.5);
        assert_eq!(tablet.board().strokes[0].color, PenColor::Blue);
    }
}
