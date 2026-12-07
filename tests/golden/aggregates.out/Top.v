`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [11:0] p,
    input wire [11:0] raw,
    input wire [7:0] code,
    input wire valid,
    output wire [5:0] gray,
    output wire [11:0] swapped,
    output wire [11:0] decoded,
    output wire same,
    output wire [12:0] \tagged ,
    output wire [7:0] cmd,
    output wire [3:0] count
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [11:0] acc;
    initial acc = 12'd0;
    wire [3:0] r = p[11:8];
    wire [3:0] g = p[7:4];
    wire [3:0] b = p[3:0];
    wire [11:0] _t28 = {{b, g}, r};
    wire [3:0] _t30 = code[7:4];
    wire [3:0] _t44 = acc[11:8];
    always @(posedge clk) begin
        if (rst) begin
            acc <= 12'd0;
        end else begin
            acc <= valid ? {_t44 + 4'd1, acc[7:0]} : acc;
        end
    end
    assign gray = {1'b0, {1'b0, r} + {1'b0, g}} + {2'd0, b};
    assign swapped = _t28;
    assign decoded = raw;
    assign same = raw == p;
    assign \tagged = {_t28, valid};
    assign cmd = {{1'b0, _t30} < 5'ha ? _t30 : {4{1'bx}}, code[3:0]};
    assign count = _t44;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
