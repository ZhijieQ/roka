-- Files that a record and its rows name in a field (pictured.rs).
CREATE TABLE through.album (
  id         uuid PRIMARY KEY,
  account_id uuid NOT NULL,
  cover_id   uuid REFERENCES roka_files.file,
  back_id    uuid REFERENCES roka_files.file,
  like_id    uuid REFERENCES roka_files.file
);
CREATE TABLE through.album_page (
  album_id uuid NOT NULL REFERENCES through.album ON DELETE CASCADE,
  page_no  integer NOT NULL,
  scan_id  uuid REFERENCES roka_files.file,
  PRIMARY KEY (album_id, page_no)
);
