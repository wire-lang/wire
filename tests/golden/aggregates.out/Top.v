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
    wire [4:0] _t21 = {1'd0, r};
    wire [3:0] g = p[7:4];
    wire [4:0] _t22 = {1'd0, g};
    wire [4:0] _t23 = _t21 + _t22;
    wire [5:0] _t24 = {1'd0, _t23};
    wire [3:0] b = p[3:0];
    wire [5:0] _t25 = {2'd0, b};
    wire [7:0] _t27 = {b, g};
    wire [11:0] _t28 = {_t27, r};
    wire [3:0] _t30 = code[7:4];
    wire [4:0] _t31 = {1'd0, _t30};
    wire _t33 = _t31 < 5'd10;
    wire [3:0] _t35 = _t33 ? _t30 : {4{1'bx}};
    wire [3:0] _t36 = code[3:0];
    wire [3:0] _t38 = acc[11:8];
    wire [3:0] _t40 = _t38 + 4'd1;
    wire [7:0] _t41 = acc[7:0];
    wire [11:0] _t42 = {_t40, _t41};
    wire [11:0] _t43 = valid ? _t42 : acc;
    always @(posedge clk) begin
        if (rst) begin
            acc <= 12'd0;
        end else begin
            acc <= _t43;
        end
    end
    assign gray = _t24 + _t25;
    assign swapped = _t28;
    assign decoded = raw;
    assign same = raw == p;
    assign \tagged = {_t28, valid};
    assign cmd = {_t35, _t36};
    assign count = acc[11:8];
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
