// Top  (aggregates.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    // p: Pixel
    //   [11:8] r
    //   [7:4] g
    //   [3:0] b
    input wire [11:0] p,
    input wire [11:0] raw,
    input wire [7:0] code,
    input wire valid,
    output wire [5:0] gray,
    // swapped: Pixel
    //   [11:8] r
    //   [7:4] g
    //   [3:0] b
    output wire [11:0] swapped,
    // decoded: Pixel
    //   [11:8] r
    //   [7:4] g
    //   [3:0] b
    output wire [11:0] decoded,
    output wire same,
    // tagged: (Pixel, bool)
    //   [12:9] 0.r
    //   [8:5] 0.g
    //   [4:1] 0.b
    //   [0] 1
    output wire [12:0] \tagged ,
    // cmd: Cmd
    //   [7:4] slot
    //   [3:0] data
    output wire [7:0] cmd,
    output wire [3:0] count
);
    reg [11:0] acc;
    initial acc = 12'd0;
    wire [3:0] r = p[11:8];
    wire [3:0] g = p[7:4];
    wire [3:0] b = p[3:0];
    wire [3:0] cmd_t0 = code[7:4];
    always @(posedge clk) begin
        if (rst) begin
            acc <= 12'd0;
        end else begin
            acc <= valid ? {count + 4'd1, acc[7:0]} : acc;
        end
    end
    assign gray = {1'b0, {1'b0, r} + {1'b0, g}} + {2'd0, b};
    assign swapped = {{b, g}, r};
    assign decoded = raw;
    assign same = raw == p;
    assign \tagged = {swapped, valid};
    assign cmd = {{1'b0, cmd_t0} < 5'ha ? cmd_t0 : {4{1'bx}}, code[3:0]};
    assign count = acc[11:8];
endmodule
