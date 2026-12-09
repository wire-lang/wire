// AsStream::<u<8>>  (src/root.wire)
`timescale 1ns / 1ns
module AsStream__T_u8 (
    input wire [7:0] data,
    input wire valid,
    input wire dst_ready,
    output wire ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    assign ready = dst_ready;
    assign dst_valid = valid;
    assign dst_data = data;
endmodule
