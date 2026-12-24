use std::collections::VecDeque;

use crate::chunk::chunk_payload_data::{ChunkPayloadData, PayloadProtocolIdentifier};
use crate::error::{Error, Result};
use crate::util::*;

// The queues below are kept in serial number order by inserting at the partition point. A
// FORWARD-TSN can leave numbers in them that span more than half the number space; the serial
// order means nothing there, and neither does the place such a chunk gets.

/// chunkSet is a set of chunks that share the same SSN
#[derive(Debug, Clone)]
pub(crate) struct ChunkSet {
    /// used only with the ordered chunks
    pub(crate) ssn: u16,
    pub(crate) ppi: PayloadProtocolIdentifier,
    pub(crate) chunks: VecDeque<ChunkPayloadData>,
}

impl ChunkSet {
    pub(crate) fn new(ssn: u16, ppi: PayloadProtocolIdentifier) -> Self {
        ChunkSet {
            ssn,
            ppi,
            chunks: VecDeque::new(),
        }
    }

    pub(crate) fn push(&mut self, chunk: ChunkPayloadData) -> bool {
        // check if dup
        let pos = self.chunks.partition_point(|c| sna32lt(c.tsn, chunk.tsn));
        if self.chunks.get(pos).is_some_and(|c| c.tsn == chunk.tsn) {
            return false;
        }
        self.chunks.insert(pos, chunk);

        // Check if we now have a complete set
        self.is_complete()
    }

    pub(crate) fn is_complete(&self) -> bool {
        // Condition for complete set
        //   0. Has at least one chunk.
        //   1. Begins with beginningFragment set to true
        //   2. Ends with endingFragment set to true
        //   3. TSN monotinically increase by 1 from beginning to end

        // 0.
        let n_chunks = self.chunks.len();
        if n_chunks == 0 {
            return false;
        }

        // 1.
        if !self.chunks[0].beginning_fragment {
            return false;
        }

        // 2.
        if !self.chunks[n_chunks - 1].ending_fragment {
            return false;
        }

        // 3.
        // Fragments must have contiguous TSN
        // From RFC 4960 Section 3.3.1:
        //   When a user message is fragmented into multiple chunks, the TSNs are
        //   used by the receiver to reassemble the message.  This means that the
        //   TSNs for each fragment of a fragmented user message MUST be strictly
        //   sequential.
        // They are sorted and distinct, so the two ends tell whether one is missing.
        let span = self.chunks[n_chunks - 1]
            .tsn
            .wrapping_sub(self.chunks[0].tsn);
        span as usize == n_chunks - 1
    }
}

#[derive(Default, Debug)]
pub(crate) struct ReassemblyQueue {
    pub(crate) si: u16,
    pub(crate) next_ssn: u16,
    /// expected SSN for next ordered chunk
    pub(crate) ordered: VecDeque<ChunkSet>,
    pub(crate) unordered: VecDeque<ChunkSet>,
    pub(crate) unordered_chunks: VecDeque<ChunkPayloadData>,
    pub(crate) n_bytes: usize,
    pub(crate) n_chunks: usize,
}

impl ReassemblyQueue {
    /// From RFC 4960 Sec 6.5:
    ///   The Stream Sequence Number in all the streams MUST start from 0 when
    ///   the association is Established.  Also, when the Stream Sequence
    ///   Number reaches the value 65535 the next Stream Sequence Number MUST
    ///   be set to 0.
    pub(crate) fn new(si: u16) -> Self {
        ReassemblyQueue {
            si,
            next_ssn: 0, // From RFC 4960 Sec 6.5:
            ordered: VecDeque::new(),
            unordered: VecDeque::new(),
            unordered_chunks: VecDeque::new(),
            n_bytes: 0,
            n_chunks: 0,
        }
    }

    pub(crate) fn push(&mut self, chunk: ChunkPayloadData) -> bool {
        if chunk.stream_identifier != self.si {
            return false;
        }

        if chunk.unordered {
            // First, insert into unordered_chunks array
            //atomic.AddUint64(&r.n_bytes, uint64(len(chunk.userData)))
            self.n_bytes += chunk.user_data.len();
            self.n_chunks += 1;
            let pos = self
                .unordered_chunks
                .partition_point(|c| sna32lt(c.tsn, chunk.tsn));
            self.unordered_chunks.insert(pos, chunk);

            // Scan unordered_chunks that are contiguous (in TSN)
            // If found, append the complete set to the unordered array
            if let Some(cset) = self.find_complete_unordered_chunk_set(pos) {
                self.unordered.push_back(cset);
                return true;
            }

            false
        } else {
            // This is an ordered chunk
            if sna16lt(chunk.stream_sequence_number, self.next_ssn) {
                return false;
            }

            // Check if a chunkSet with the SSN already exists
            let ssn = chunk.stream_sequence_number;
            let pos = self.ordered.partition_point(|s| sna16lt(s.ssn, ssn));
            if self.ordered.get(pos).is_none_or(|s| s.ssn != ssn) {
                // If not found, create a new chunkSet
                self.ordered
                    .insert(pos, ChunkSet::new(ssn, chunk.payload_type));
            }

            let set = &mut self.ordered[pos];
            let (n_bytes, n_chunks) = (chunk.user_data.len(), set.chunks.len());
            let ok = set.push(chunk);
            if set.chunks.len() > n_chunks {
                self.n_bytes += n_bytes;
                self.n_chunks += 1;
            }

            ok
        }
    }

    /// Takes out the message the chunk at `pos`, the newest one, completes. No other can be
    /// complete: it would have been taken when its own last chunk arrived.
    fn find_complete_unordered_chunk_set(&mut self, pos: usize) -> Option<ChunkSet> {
        let chunks = &self.unordered_chunks;
        // Whether the chunk at `i` continues the message of the one before it
        let continues = |i: usize| {
            !chunks[i].beginning_fragment
                && !chunks[i - 1].ending_fragment
                && chunks[i].tsn == chunks[i - 1].tsn.wrapping_add(1)
        };

        // Both ways in turn: the nearer dead end stops the search.
        let (mut start, mut end) = (pos, pos);
        while !(chunks[start].beginning_fragment && chunks[end].ending_fragment) {
            if !chunks[end].ending_fragment {
                end += 1;
                if end == chunks.len() || !continues(end) {
                    return None;
                }
            }
            if !chunks[start].beginning_fragment {
                if start == 0 || !continues(start) {
                    return None;
                }
                start -= 1;
            }
        }

        let chunks: VecDeque<ChunkPayloadData> = self.unordered_chunks.drain(start..=end).collect();

        let mut chunk_set = ChunkSet::new(0, chunks[0].payload_type);
        chunk_set.chunks = chunks;

        Some(chunk_set)
    }

    pub(crate) fn is_readable(&self) -> bool {
        // Check unordered first
        if !self.unordered.is_empty() {
            // The chunk sets in r.unordered should all be complete.
            return true;
        }

        // Check ordered sets
        if !self.ordered.is_empty() {
            let cset = &self.ordered[0];
            if cset.is_complete() && sna16lte(cset.ssn, self.next_ssn) {
                return true;
            }
        }
        false
    }

    pub(crate) fn read(&mut self, buf: &mut [u8]) -> Result<(usize, PayloadProtocolIdentifier)> {
        // Check unordered first
        let cset = if let Some(cset) = self.unordered.pop_front() {
            cset
        } else if let Some(cset) = self.ordered.front() {
            // Now, check ordered
            if !cset.is_complete() {
                return Err(Error::ErrTryAgain);
            }
            if sna16gt(cset.ssn, self.next_ssn) {
                return Err(Error::ErrTryAgain);
            }
            if cset.ssn == self.next_ssn {
                // From RFC 4960 Sec 6.5:
                self.next_ssn = self.next_ssn.wrapping_add(1);
            }
            self.ordered.pop_front().ok_or(Error::ErrTryAgain)?
        } else {
            return Err(Error::ErrTryAgain);
        };

        self.n_chunks -= cset.chunks.len();

        // Concat all fragments into the buffer
        let mut n_written = 0;
        let mut err = None;
        for c in &cset.chunks {
            let to_copy = c.user_data.len();
            self.subtract_num_bytes(to_copy);
            if err.is_none() {
                let n = std::cmp::min(to_copy, buf.len() - n_written);
                buf[n_written..n_written + n].copy_from_slice(&c.user_data[..n]);
                n_written += n;
                if n < to_copy {
                    err = Some(Error::ErrShortBuffer { size: buf.len() });
                }
            }
        }

        if let Some(err) = err {
            Err(err)
        } else {
            Ok((n_written, cset.ppi))
        }
    }

    /// Use last_ssn to locate a chunkSet then remove it if the set has
    /// not been complete
    pub(crate) fn forward_tsn_for_ordered(&mut self, last_ssn: u16) {
        let (mut n_bytes, mut n_chunks) = (0, 0);
        self.ordered.retain(|s| {
            let keep = !sna16lte(s.ssn, last_ssn) || s.is_complete();
            if !keep {
                n_bytes += s.chunks.iter().map(|c| c.user_data.len()).sum::<usize>();
                n_chunks += s.chunks.len();
            }
            keep
        });
        self.subtract_num_bytes(n_bytes);
        self.n_chunks -= n_chunks;

        // Finally, forward next_ssn
        if sna16lte(self.next_ssn, last_ssn) {
            self.next_ssn = last_ssn.wrapping_add(1);
        }
    }

    /// Remove all fragments in the unordered sets that contains chunks
    /// equal to or older than `new_cumulative_tsn`.
    /// We know all sets in the r.unordered are complete ones.
    /// Just remove chunks that are equal to or older than new_cumulative_tsn
    /// from the unordered_chunks
    pub(crate) fn forward_tsn_for_unordered(&mut self, new_cumulative_tsn: u32) {
        let mut last_idx: isize = -1;
        for (i, c) in self.unordered_chunks.iter().enumerate() {
            if sna32gt(c.tsn, new_cumulative_tsn) {
                break;
            }
            last_idx = i as isize;
        }
        if last_idx >= 0 {
            for i in 0..(last_idx + 1) as usize {
                self.subtract_num_bytes(self.unordered_chunks[i].user_data.len());
            }
            self.unordered_chunks.drain(..(last_idx + 1) as usize);
            self.n_chunks -= (last_idx + 1) as usize;
        }
    }

    pub(crate) fn subtract_num_bytes(&mut self, n_bytes: usize) {
        if self.n_bytes >= n_bytes {
            self.n_bytes -= n_bytes;
        } else {
            self.n_bytes = 0;
        }
    }

    pub(crate) fn get_num_bytes(&self) -> usize {
        self.n_bytes
    }

    pub(crate) fn get_num_chunks(&self) -> usize {
        self.n_chunks
    }
}
