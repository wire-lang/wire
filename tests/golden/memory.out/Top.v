`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire we,
    input wire [2:0] wa,
    input wire [7:0] wd,
    input wire [2:0] ra,
    input wire [2:0] sel,
    output wire [7:0] square,
    output wire [7:0] old,
    output wire [7:0] latest,
    output wire [7:0] glyph,
    output wire [3:0] count,
    output wire [7:0] picked
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] squares [0:7];
    initial begin
        squares[0] = 8'd0;
        squares[1] = 8'd1;
        squares[2] = 8'd4;
        squares[3] = 8'd9;
        squares[4] = 8'd16;
        squares[5] = 8'd25;
        squares[6] = 8'd36;
        squares[7] = 8'd49;
    end
    reg [7:0] ram [0:7];
    initial begin
        ram[0] = 8'd0;
        ram[1] = 8'd0;
        ram[2] = 8'd0;
        ram[3] = 8'd0;
        ram[4] = 8'd0;
        ram[5] = 8'd0;
        ram[6] = 8'd0;
        ram[7] = 8'd0;
    end
    reg [7:0] shadow [0:7];
    reg [7:0] font [0:3];
    initial begin
        font[0] = 8'd60;
        font[1] = 8'd66;
        font[2] = 8'd126;
        font[3] = 8'd66;
    end
    reg [7:0] _t27;
    reg [2:0] _t28_address;
    reg [3:0] n;
    initial n = 4'd0;
    wire [7:0] _t26 = squares[ra];
    wire [7:0] _t5 = _t26;
    wire [7:0] _t6 = _t27;
    wire [7:0] _t28 = shadow[_t28_address];
    wire [7:0] _t7 = _t28;
    wire [1:0] _t29 = n[1:0];
    wire [7:0] _t30 = font[_t29];
    wire [7:0] _t8 = _t30;
    wire [3:0] _t9 = n;
    wire [2:0] _t33 = 3'd0;
    wire _t34 = sel == _t33;
    wire [2:0] _t35 = 3'd3;
    wire _t36 = sel < _t35;
    wire [7:0] _t37 = 8'd0;
    wire [7:0] _t38 = we ? _t7 : _t37;
    wire [7:0] _t39 = _t36 ? _t6 : _t38;
    wire [7:0] _t40 = _t34 ? _t5 : _t39;
    wire [7:0] _t10 = _t40;
    wire [3:0] _t12 = 4'd1;
    wire [3:0] _t13 = n + _t12;
    wire _t14 = 1'd1;
    wire _t15 = 1'd1;
    wire [2:0] _t16 = n[2:0];
    wire [2:0] _t17 = n[2:0];
    wire [7:0] _t18 = squares[_t17];
    wire _t19 = 1'd1;
    wire _t20 = 1'd0;
    wire _t21 = we ? _t14 : _t20;
    wire _t22 = 1'd0;
    wire _t23 = we ? _t15 : _t22;
    wire _t24 = 1'd0;
    wire _t25 = we ? _t24 : _t19;
    wire [2:0] _t31 = 3'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [7:0] _t32 = squares[_t31];
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            n <= 4'd0;
        end else begin
            n <= _t13;
        end
    end
    always @(posedge clk) begin
        if (_t21) ram[wa] <= wd;
        if (_t25) ram[_t16] <= _t18;
        _t27 <= ram[ra];
    end
    always @(posedge clk) begin
        if (_t23) shadow[wa] <= wd;
        _t28_address <= ra;
    end
    assign square = _t5;
    assign old = _t6;
    assign latest = _t7;
    assign glyph = _t8;
    assign count = _t9;
    assign picked = _t10;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
