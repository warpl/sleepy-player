//! Reordering the play queue while keeping track of the song that is playing.

/// Inserts `item` before position `slot` (0 to `len`).
pub fn insert<T>(queue: &mut Vec<T>, current: &mut Option<usize>, slot: usize, item: T) {
    let slot = slot.min(queue.len());
    queue.insert(slot, item);
    if let Some(c) = current
        && *c >= slot
    {
        *c += 1;
    }
}

/// Moves the item at `from` so it sits before position `slot` of the queue as
/// it was before the move. Dropping an item next to itself changes nothing.
pub fn move_item<T>(queue: &mut Vec<T>, current: &mut Option<usize>, from: usize, slot: usize) {
    let slot = slot.min(queue.len());
    let dest = if slot > from { slot - 1 } else { slot };
    if dest == from {
        return;
    }
    let item = queue.remove(from);
    queue.insert(dest, item);
    if let Some(c) = current {
        if *c == from {
            *c = dest;
        } else {
            if *c > from {
                *c -= 1;
            }
            if *c >= dest {
                *c += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue() -> Vec<char> {
        vec!['a', 'b', 'c', 'd']
    }

    #[test]
    fn insert_shifts_the_playing_index_only_when_it_is_at_or_after_the_slot() {
        let mut q = queue();
        let mut cur = Some(2); // c
        insert(&mut q, &mut cur, 3, 'x');
        assert_eq!((q.iter().collect::<String>(), cur), ("abcxd".to_owned(), Some(2)));
        insert(&mut q, &mut cur, 0, 'y');
        assert_eq!((q[cur.unwrap()], cur), ('c', Some(3)));
        insert(&mut q, &mut cur, 99, 'z');
        assert_eq!(q.last(), Some(&'z'));
    }

    #[test]
    fn moving_forward_and_back_keeps_the_same_song_playing() {
        for playing in 0..4 {
            for from in 0..4 {
                for slot in 0..=4 {
                    let mut q = queue();
                    let mut cur = Some(playing);
                    let song = q[playing];
                    move_item(&mut q, &mut cur, from, slot);
                    assert_eq!(q[cur.unwrap()], song, "playing {playing}, from {from}, slot {slot}");
                    let mut sorted = q.clone();
                    sorted.sort();
                    assert_eq!(sorted, queue(), "nothing lost");
                }
            }
        }
    }

    #[test]
    fn moves_land_where_dropped() {
        let mut q = queue();
        move_item(&mut q, &mut None, 0, 3);
        assert_eq!(q.iter().collect::<String>(), "bcad");
        let mut q = queue();
        move_item(&mut q, &mut None, 3, 1);
        assert_eq!(q.iter().collect::<String>(), "adbc");
        let mut q = queue();
        move_item(&mut q, &mut None, 1, 1);
        move_item(&mut q, &mut None, 1, 2);
        assert_eq!(q, queue(), "dropping beside itself is a no-op");
    }
}
